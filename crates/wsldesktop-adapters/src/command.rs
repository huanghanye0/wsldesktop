use async_channel::{Receiver, Sender, TrySendError};
use std::{
    io::{self, Read, Write},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use wsldesktop_core::{
    diagnostic::{
        CommandEngine, CommandId, CommandOrigin, DiagnosticContext, OUTPUT_LIMIT_BYTES,
        StreamingRedactor,
    },
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, CommandOutput, CommandRunner, CommandSpec},
};

#[cfg(windows)]
pub(crate) mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandLine {
    stream: OutputStream,
    text: String,
}
impl CommandLine {
    pub fn stream(&self) -> OutputStream {
        self.stream
    }
    pub fn text(&self) -> &str {
        &self.text
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandEvent {
    Line(CommandLine),
    Finished(DomainResult<CommandOutput>),
}

pub struct RunningCommand {
    receiver: Receiver<CommandEvent>,
    stop: CancellationToken,
    worker: Option<JoinHandle<()>>,
}
impl RunningCommand {
    pub async fn recv(&self) -> Option<CommandEvent> {
        self.receiver.recv().await.ok()
    }
    pub fn recv_blocking(&self) -> Option<CommandEvent> {
        self.receiver.recv_blocking().ok()
    }
    pub fn cancel(&self) {
        self.stop.cancel();
    }
    pub fn wait(self) -> DomainResult<CommandOutput> {
        while let Some(event) = self.recv_blocking() {
            if let CommandEvent::Finished(result) = event {
                return result;
            }
        }
        Err(DomainError::new(ErrorKind::CommandFailed))
    }
}
impl Drop for RunningCommand {
    fn drop(&mut self) {
        self.stop.cancel();
        self.receiver.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub struct Win32CommandRunner;
impl Win32CommandRunner {
    pub fn start(
        &self,
        command: CommandSpec,
        cancellation: CancellationToken,
    ) -> DomainResult<RunningCommand> {
        self.start_inner(command, cancellation, true)
    }
    fn prepare_context(command: &CommandSpec) -> DiagnosticContext {
        let mut context = command.diagnostic_context(next_id(), engine(command));
        if let Some(origin) = COMMAND_ORIGIN.with(std::cell::Cell::get) {
            context = context.with_origin(origin);
        }
        if context.origin() == CommandOrigin::UserOperation {
            record_command(context.clone());
        }
        context
    }
    fn finalize_result(result: DomainResult<CommandOutput>) -> DomainResult<CommandOutput> {
        let result = result.map_err(|error| {
            if let Some(context) = error.diagnostic().cloned() {
                error.with_diagnostic(context.with_failure())
            } else {
                error
            }
        });
        let diagnostic = match &result {
            Ok(output) => output.diagnostic().cloned(),
            Err(error) => error.diagnostic().cloned(),
        };
        if let Some(context) = diagnostic {
            record_command(context);
        }
        result
    }
    fn start_inner(
        &self,
        command: CommandSpec,
        cancellation: CancellationToken,
        streaming: bool,
    ) -> DomainResult<RunningCommand> {
        let context = Self::prepare_context(&command);
        let failure_context = context.clone();
        let (sender, receiver) = async_channel::bounded(64);
        let stop = CancellationToken::default();
        let worker_stop = stop.clone();
        let worker = thread::Builder::new()
            .name("command-io".into())
            .spawn(move || {
                let result = Self::finalize_result(execute(
                    &command,
                    &cancellation,
                    &worker_stop,
                    Some(&sender),
                    streaming,
                    context,
                ));
                let _ = publish(&sender, CommandEvent::Finished(result), || {
                    sender.is_closed()
                });
            })
            .map_err(|error| {
                let context = failure_context
                    .with_failure()
                    .with_output("", &error.to_string());
                record_command(context.clone());
                DomainError::new(ErrorKind::CommandFailed).with_diagnostic(context)
            })?;
        Ok(RunningCommand {
            receiver,
            stop,
            worker: Some(worker),
        })
    }
}
impl CommandRunner for Win32CommandRunner {
    fn supports_concurrent_queries(&self) -> bool {
        true
    }
    fn run_streaming(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
        sink: &dyn wsldesktop_core::ports::CommandLineSink,
    ) -> DomainResult<CommandOutput> {
        let execution = self.start(command.clone(), cancellation.clone())?;
        while let Some(event) = execution.recv_blocking() {
            match event {
                CommandEvent::Line(line) => {
                    let stream = match line.stream() {
                        OutputStream::Stdout => wsldesktop_core::ports::CommandStream::Stdout,
                        OutputStream::Stderr => wsldesktop_core::ports::CommandStream::Stderr,
                    };
                    sink.line(stream, line.text())?;
                }
                CommandEvent::Finished(result) => return result,
            }
        }
        Err(DomainError::new(ErrorKind::CommandFailed))
    }
    fn start_background(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<Box<dyn Send>> {
        Ok(Box::new(self.start_inner(
            command.clone(),
            cancellation.clone(),
            false,
        )?))
    }
    fn run(
        &self,
        command: &CommandSpec,
        cancellation: &CancellationToken,
    ) -> DomainResult<CommandOutput> {
        let context = Self::prepare_context(command);
        let stop = CancellationToken::default();
        Self::finalize_result(execute(command, cancellation, &stop, None, false, context))
    }
}

pub(crate) fn next_id() -> CommandId {
    crate::lock_unpoisoned(&command_log()).allocate_id()
}
pub fn command_log() -> std::sync::Arc<std::sync::Mutex<wsldesktop_core::log_ring::CommandLogRing>>
{
    static LOG: std::sync::OnceLock<
        std::sync::Arc<std::sync::Mutex<wsldesktop_core::log_ring::CommandLogRing>>,
    > = std::sync::OnceLock::new();
    LOG.get_or_init(Default::default).clone()
}
pub(crate) fn record_command(context: DiagnosticContext) {
    let log = command_log();
    let logged = {
        let mut log = crate::lock_unpoisoned(&log);
        let previous = log.revision();
        log.push(context.clone());
        log.revision() != previous
    };
    if logged {
        let message = if context.is_failed() {
            "Command failed"
        } else if context.exit_code().is_some() {
            "Command completed"
        } else {
            "Command started"
        };
        tracing::info!(context = ?context, "{message}");
    }
}
thread_local! { static COMMAND_ORIGIN: std::cell::Cell<Option<CommandOrigin>> = const { std::cell::Cell::new(None) }; }
pub fn with_command_origin<R>(origin: CommandOrigin, run: impl FnOnce() -> R) -> R {
    struct Restore(Option<CommandOrigin>);
    impl Drop for Restore {
        fn drop(&mut self) {
            COMMAND_ORIGIN.with(|origin| origin.set(self.0));
        }
    }
    let _restore = Restore(COMMAND_ORIGIN.with(|current| current.replace(Some(origin))));
    run()
}
pub(crate) fn current_command_origin() -> Option<CommandOrigin> {
    COMMAND_ORIGIN.with(std::cell::Cell::get)
}
pub(crate) fn with_optional_command_origin<R>(
    origin: Option<CommandOrigin>,
    run: impl FnOnce() -> R,
) -> R {
    if let Some(origin) = origin {
        with_command_origin(origin, run)
    } else {
        run()
    }
}
pub(crate) fn with_default_command_origin<R>(origin: CommandOrigin, run: impl FnOnce() -> R) -> R {
    if COMMAND_ORIGIN.with(|current| current.get().is_some()) {
        run()
    } else {
        with_command_origin(origin, run)
    }
}
pub(crate) fn output_context(
    command: &CommandSpec,
    output: &CommandOutput,
    engine: CommandEngine,
) -> DiagnosticContext {
    output.diagnostic().cloned().unwrap_or_else(|| {
        command
            .diagnostic_context(CommandId::default(), engine)
            .with_output(
                &decode_output(output.stdout()),
                &decode_output(output.stderr()),
            )
            .with_exit_code(output.exit_code().unwrap_or(-1))
            .with_duration_ms(output.duration_ms())
    })
}
fn engine(command: &CommandSpec) -> CommandEngine {
    match command
        .program()
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("wsl.exe" | "wsl") => CommandEngine::Wsl,
        Some("wslc.exe" | "wslc") => CommandEngine::Wslc,
        _ => CommandEngine::Other,
    }
}
fn publish(
    sender: &Sender<CommandEvent>,
    mut event: CommandEvent,
    is_stopped: impl Fn() -> bool,
) -> bool {
    loop {
        match sender.try_send(event) {
            Ok(()) => return true,
            Err(TrySendError::Full(returned)) => event = returned,
            Err(TrySendError::Closed(_)) => return false,
        }
        if is_stopped() {
            return false;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(windows)]
fn interruption(
    command: &CommandSpec,
    cancellation: &CancellationToken,
    stop: &CancellationToken,
    started: Instant,
) -> Option<ErrorKind> {
    if cancellation.is_cancelled() || stop.is_cancelled() {
        Some(ErrorKind::Cancelled)
    } else if command
        .timeout()
        .is_some_and(|limit| started.elapsed() >= limit)
    {
        Some(ErrorKind::CommandTimeout)
    } else {
        None
    }
}

#[cfg(not(windows))]
fn execute(
    _: &CommandSpec,
    _: &CancellationToken,
    _: &CancellationToken,
    _: Option<&Sender<CommandEvent>>,
    _: bool,
    context: DiagnosticContext,
) -> DomainResult<CommandOutput> {
    Err(DomainError::new(ErrorKind::UnsupportedCapability).with_diagnostic(context))
}

#[cfg(windows)]
enum PipeMessage {
    Bytes(OutputStream, Vec<u8>),
    End(OutputStream, io::Result<()>),
    Stdin(io::Result<()>),
}

#[cfg(windows)]
fn execute(
    command: &CommandSpec,
    cancellation: &CancellationToken,
    stop: &CancellationToken,
    sender: Option<&Sender<CommandEvent>>,
    streaming: bool,
    context: DiagnosticContext,
) -> DomainResult<CommandOutput> {
    let started = Instant::now();
    if cancellation.is_cancelled() || stop.is_cancelled() {
        return Err(DomainError::new(ErrorKind::Cancelled).with_diagnostic(context));
    }
    let (mut child, stdout, stderr, mut stdin) = windows::spawn(command).map_err(|error| {
        DomainError::new(ErrorKind::CommandFailed)
            .with_diagnostic(context.clone().with_output("", &error.to_string()))
    })?;
    let (pipe_sender, pipe_receiver) = mpsc::sync_channel(64);
    let mut readers = Vec::with_capacity(2);
    for (stream, mut pipe) in [
        (OutputStream::Stdout, stdout),
        (OutputStream::Stderr, stderr),
    ] {
        let pipe_sender = pipe_sender.clone();
        readers.push(thread::spawn(move || {
            let mut buffer = [0; 32 * 1024];
            let result = loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break Ok(()),
                    Ok(count) => {
                        if pipe_sender
                            .send(PipeMessage::Bytes(stream, buffer[..count].to_vec()))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break Ok(()),
                    Err(error) => break Err(error),
                }
            };
            let _ = pipe_sender.send(PipeMessage::End(stream, result));
        }));
    }
    let input = command.stdin().map(<[u8]>::to_vec);
    let hold_stdin = command.is_stdin_held();
    let input_stop = CancellationToken::default();
    let mut written;
    let writer = if input.is_some() || hold_stdin {
        written = false;
        let writer_stop = input_stop.clone();
        let pipe_sender = pipe_sender.clone();
        Some(thread::spawn(move || {
            let result = if let Some(input) = input {
                stdin.write_all(&input)
            } else {
                while hold_stdin && !writer_stop.is_cancelled() {
                    thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            };
            drop(stdin);
            let _ = pipe_sender.send(PipeMessage::Stdin(result));
        }))
    } else {
        drop(stdin);
        written = true;
        None
    };
    drop(pipe_sender);
    let mut captures = [Capture::new(streaming), Capture::new(streaming)];
    let mut outputs = [StreamOutput::default(), StreamOutput::default()];
    let publish_ctx = StreamPublishContext {
        streaming,
        sender,
        command,
        cancellation,
        stop,
        started,
    };
    let mut ended = 0;
    let mut exit = None;
    let mut failure = None;
    while ended != 2 || !written || exit.is_none() {
        if failure.is_none() {
            failure = interruption(command, cancellation, stop, started);
        }
        if exit.is_none() {
            match child.poll() {
                Ok(code) => exit = code,
                Err(_) => {
                    failure = Some(ErrorKind::CommandFailed);
                    child.stop();
                    break;
                }
            }
        }
        if failure.is_some() || exit.is_some() {
            input_stop.cancel();
            child.stop();
        }
        if ended == 2 && written && exit.is_none() {
            let wait_budget = command
                .timeout()
                .map(|limit| limit.saturating_sub(started.elapsed()))
                .unwrap_or(Duration::from_millis(10))
                .min(Duration::from_millis(10));
            match child.wait_timeout(wait_budget) {
                Ok(code) => exit = code,
                Err(_) => {
                    failure = Some(ErrorKind::CommandFailed);
                    child.stop();
                    break;
                }
            }
            continue;
        }
        match pipe_receiver.recv_timeout(Duration::from_millis(10)) {
            Ok(PipeMessage::Bytes(stream, bytes)) => {
                let ix = usize::from(stream == OutputStream::Stderr);
                if !captures[ix].append(&bytes) {
                    failure = Some(ErrorKind::CommandFailed);
                }
                if failure.is_none() {
                    failure = publish_ctx.push(&mut outputs[ix], stream, &bytes, false, false);
                }
            }
            Ok(PipeMessage::End(stream, result)) => {
                ended += 1;
                if result.is_err() && failure.is_none() {
                    failure = Some(ErrorKind::CommandFailed);
                }
                if failure.is_none() {
                    let ix = usize::from(stream == OutputStream::Stderr);
                    failure = publish_ctx.push(&mut outputs[ix], stream, &[], true, false);
                }
            }
            Ok(PipeMessage::Stdin(result)) => {
                written = true;
                if result.is_err() && failure.is_none() {
                    failure = Some(ErrorKind::CommandFailed);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) if failure.is_none() => {
                for (ix, stream) in [(0, OutputStream::Stdout), (1, OutputStream::Stderr)] {
                    if let Some(error) =
                        publish_ctx.push(&mut outputs[ix], stream, &[], false, true)
                    {
                        failure = Some(error);
                        break;
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) if ended == 2 && written => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                failure = Some(ErrorKind::CommandFailed);
                break;
            }
        }
    }
    drop(pipe_receiver);
    for reader in readers {
        let _ = reader.join();
    }
    input_stop.cancel();
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let duration = windows::duration_ms(started);
    let mut context = context
        .with_output(&outputs[0].diagnostic, &outputs[1].diagnostic)
        .with_duration_ms(duration);
    if let Some(code) = exit {
        context = context.with_exit_code(code);
    }
    if let Some(kind) = failure {
        return Err(DomainError::new(kind).with_diagnostic(context));
    }
    let [stdout, stderr] = captures;
    Ok(CommandOutput::new(exit, stdout.bytes, stderr.bytes)
        .with_duration_ms(duration)
        .with_diagnostic(context))
}

#[cfg(windows)]
#[derive(Default)]
struct StreamOutput {
    decoder: LineDecoder,
    redactor: StreamingRedactor,
    diagnostic: String,
}

#[cfg(windows)]
struct StreamPublishContext<'a> {
    streaming: bool,
    sender: Option<&'a Sender<CommandEvent>>,
    command: &'a CommandSpec,
    cancellation: &'a CancellationToken,
    stop: &'a CancellationToken,
    started: Instant,
}

#[cfg(windows)]
impl StreamPublishContext<'_> {
    fn push(
        &self,
        out: &mut StreamOutput,
        stream: OutputStream,
        bytes: &[u8],
        eof: bool,
        idle: bool,
    ) -> Option<ErrorKind> {
        if !self.streaming && out.diagnostic.len() >= OUTPUT_LIMIT_BYTES {
            if !eof && !idle {
                out.decoder.suppress();
            }
            return None;
        }
        let lines = out.decoder.push_inner(bytes, eof, idle);
        let err = self.publish_lines(stream, lines, &mut out.redactor, &mut out.diagnostic);
        if !self.streaming && !eof && !idle && out.diagnostic.len() >= OUTPUT_LIMIT_BYTES {
            out.decoder.suppress();
        }
        err
    }

    fn publish_lines(
        &self,
        stream: OutputStream,
        lines: Vec<String>,
        redactor: &mut StreamingRedactor,
        diagnostic_output: &mut String,
    ) -> Option<ErrorKind> {
        for text in lines {
            if !self.streaming && diagnostic_output.len() >= OUTPUT_LIMIT_BYTES {
                break;
            }
            let text = sanitized_line(redactor, &text);
            append_diagnostic(diagnostic_output, &text);
            if !self.streaming {
                continue;
            }
            if let Some(sender) = self.sender
                && !publish(
                    sender,
                    CommandEvent::Line(CommandLine { stream, text }),
                    || {
                        interruption(self.command, self.cancellation, self.stop, self.started)
                            .is_some()
                    },
                )
            {
                return interruption(self.command, self.cancellation, self.stop, self.started)
                    .or(Some(ErrorKind::Cancelled));
            }
        }
        None
    }
}

#[cfg(windows)]
struct Capture {
    bytes: Vec<u8>,
    streaming: bool,
}
#[cfg(windows)]
impl Capture {
    fn new(streaming: bool) -> Self {
        Self {
            bytes: Vec::new(),
            streaming,
        }
    }
    fn append(&mut self, bytes: &[u8]) -> bool {
        let limit = if self.streaming {
            OUTPUT_LIMIT_BYTES
        } else {
            16 * 1024 * 1024
        };
        if self.streaming {
            self.bytes
                .extend_from_slice(&bytes[..bytes.len().min(limit - self.bytes.len())]);
            true
        } else if self.bytes.len() + bytes.len() > limit {
            false
        } else {
            self.bytes.extend_from_slice(bytes);
            true
        }
    }
}

#[cfg(windows)]
#[derive(Default)]
struct LineDecoder {
    bytes: Vec<u8>,
    utf16: Option<bool>,
    suppressed: bool,
}
#[cfg(windows)]
impl LineDecoder {
    fn suppress(&mut self) {
        self.bytes.clear();
        self.suppressed = true;
    }
    fn push_inner(&mut self, bytes: &[u8], eof: bool, idle: bool) -> Vec<String> {
        if self.suppressed {
            return Vec::new();
        }
        self.bytes.extend_from_slice(bytes);
        if self.bytes.len() > 1024 * 1024 {
            self.suppress();
            return Vec::new();
        }
        if self.utf16.is_none() {
            if self.bytes.len() < 4 && !eof && (!idle || self.bytes.last() != Some(&10)) {
                return Vec::new();
            }
            let utf16 = self.bytes.starts_with(&[0xff, 0xfe])
                || self.bytes.contains(&0)
                || std::str::from_utf8(&self.bytes)
                    .err()
                    .is_some_and(|error| error.error_len().is_some());
            if !eof
                && !utf16
                && self
                    .bytes
                    .iter()
                    .position(|byte| *byte == 10)
                    .is_none_or(|ix| !idle && ix + 1 == self.bytes.len())
            {
                return Vec::new();
            }
            let bom = if self.bytes.starts_with(&[0xff, 0xfe]) {
                2
            } else if self.bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
                3
            } else {
                0
            };
            self.bytes.drain(..bom);
            self.utf16 = Some(utf16);
        }
        let utf16 = self.utf16.unwrap_or(false);
        let unit = if utf16 { 2 } else { 1 };
        let mut lines = Vec::new();
        let mut cursor = 0usize;
        while cursor < self.bytes.len() {
            let remaining = &self.bytes[cursor..];
            let newline = if utf16 {
                remaining
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .position(|word| *word == [10, 0])
            } else {
                remaining.iter().position(|&byte| byte == 10)
            };
            let mut count = if let Some(ix) = newline {
                (ix + 1) * unit
            } else if eof {
                remaining.len()
            } else {
                break;
            };
            if utf16 {
                count -= count % 2;
            }
            if count == 0 {
                if eof {
                    cursor = self.bytes.len();
                }
                break;
            }
            let chunk = &remaining[..count];
            lines.push(if utf16 {
                decode_utf16le_bytes(chunk)
            } else {
                String::from_utf8_lossy(chunk).into_owned()
            });
            cursor += count;
        }
        if cursor > 0 {
            self.bytes.drain(..cursor);
        }
        lines
    }
}

#[cfg(windows)]
fn sanitized_line(redactor: &mut StreamingRedactor, text: &str) -> String {
    let text = redactor
        .redact(text)
        .trim_end_matches(['\r', '\n'])
        .replace('\r', "")
        .replace('\n', " ");
    crate::truncate_utf8(&text, OUTPUT_LIMIT_BYTES).to_owned()
}

#[cfg(windows)]
fn append_diagnostic(snapshot: &mut String, line: &str) {
    if snapshot.len() >= OUTPUT_LIMIT_BYTES {
        return;
    }
    snapshot.push_str(crate::truncate_utf8(
        line,
        OUTPUT_LIMIT_BYTES - snapshot.len(),
    ));
    if snapshot.len() < OUTPUT_LIMIT_BYTES {
        snapshot.push('\n');
    }
}

fn decode_utf16le_bytes(bytes: &[u8]) -> String {
    let words: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect();
    String::from_utf16_lossy(&words)
}

pub fn decode_output(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xff, 0xfe])
        || bytes.iter().take(128).any(|byte| *byte == 0)
        || (bytes.len().is_multiple_of(2)
            && std::str::from_utf8(bytes)
                .err()
                .is_some_and(|error| error.error_len().is_some()));
    if utf16 {
        decode_utf16le_bytes(bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes))
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .into_owned()
    }
}
