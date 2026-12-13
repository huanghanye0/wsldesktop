use super::NativeWslcGateway;
use crate::{
    SamplingGuard, TemporaryPartFile, check_cancelled, invalid_id, invalid_path, io_failure,
    lock_unpoisoned, read_io, validate_host_path_or_abs,
};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wsldesktop_core::{
    diagnostic::CommandEngine,
    error::{DomainError, DomainResult, ErrorKind, IoOperation},
    ports::{CancellationToken, CommandLineSink, CommandSpec, CommandStream},
    task::TaskProgress,
    wslc::{
        ImageTransfer, TransferProgressSink, WslcFailure, classify_failure,
        progress::{ByteProgress, LayerProgressParser},
    },
};

struct Layers<'a> {
    parser: Mutex<LayerProgressParser>,
    sink: &'a dyn TransferProgressSink,
    enabled: bool,
}
impl CommandLineSink for Layers<'_> {
    fn line(&self, _: CommandStream, text: &str) -> DomainResult<()> {
        if !self.enabled {
            return Ok(());
        }
        if let Some(progress) = lock_unpoisoned(&self.parser).push(text) {
            self.sink.progress(progress)?;
        }
        Ok(())
    }
}

pub(super) fn execute(
    gateway: &NativeWslcGateway,
    session: &str,
    transfer: &ImageTransfer,
    cancellation: &CancellationToken,
    sink: &dyn TransferProgressSink,
) -> DomainResult<()> {
    check_cancelled(cancellation)?;
    match transfer {
        ImageTransfer::Pull(image) | ImageTransfer::Push(image) => super::validate_argument(image)?,
        ImageTransfer::Load(path) => {
            validate_host_path_or_abs(path)?;
            if !path.is_file() {
                return Err(invalid_path(path));
            }
        }
        ImageTransfer::Save {
            images,
            destination,
        } => {
            validate_host_path_or_abs(destination)?;
            if images.is_empty() {
                return Err(invalid_id(""));
            }
            for image in images {
                super::validate_argument(image)?;
            }
            if fs::symlink_metadata(destination).is_ok() {
                return Err(DomainError::new(ErrorKind::PathNotEmpty));
            }
        }
    }
    gateway.require_session(session)?;
    check_cancelled(cancellation)?;
    sink.progress(TaskProgress::Indeterminate)?;
    let mut args: Vec<OsString> = vec!["--session".into(), session.into()];
    let mut output = None;
    match transfer {
        ImageTransfer::Pull(image) => args.extend(["pull".into(), image.into()]),
        ImageTransfer::Push(image) => args.extend(["push".into(), image.into()]),
        ImageTransfer::Load(path) => {
            args.extend(["load".into(), "--input".into(), path.as_os_str().to_owned()])
        }
        ImageTransfer::Save {
            images,
            destination,
        } => {
            let staged = TemporaryPartFile::new(destination, "wsldesktop-image", false)?;
            args.extend([
                "save".into(),
                "--output".into(),
                staged.path.as_os_str().to_owned(),
            ]);
            args.extend(images.iter().map(OsString::from));
            output = Some(staged);
        }
    }
    let command = gateway.command(args)?.with_timeout(None);
    let layers = Layers {
        parser: Mutex::new(LayerProgressParser::default()),
        sink,
        enabled: matches!(transfer, ImageTransfer::Pull(_) | ImageTransfer::Push(_)),
    };
    let result = if let Some(output) = &output {
        let sampling = AtomicBool::new(true);
        std::thread::scope(|scope| {
            let _guard = SamplingGuard(&sampling);
            scope.spawn(|| {
                let mut progress = ByteProgress::default();
                while sampling.load(Ordering::Acquire) && !cancellation.is_cancelled() {
                    if let Ok(metadata) = fs::metadata(&output.path)
                        && let Some(progress) = progress.observe(metadata.len())
                        && sink.progress(progress).is_err()
                    {
                        cancellation.cancel();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            run(gateway, &command, cancellation, &layers, sink)
        })
    } else {
        run(gateway, &command, cancellation, &layers, sink)
    };
    result?;
    check_cancelled(cancellation)?;
    if let Some(output) = &mut output
        && let ImageTransfer::Save { destination, .. } = transfer
    {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&output.path)
            .map_err(|error| read_io(&output.path, error))?;
        let length = file
            .metadata()
            .map_err(|error| read_io(&output.path, error))?
            .len();
        file.sync_all()
            .map_err(|error| io_failure(IoOperation::Flush, &output.path, error))?;
        output.commit(destination, false)?;
        sink.progress(TaskProgress::ByteStream {
            transferred_bytes: length,
            total_bytes: None,
        })?;
    }
    Ok(())
}

fn run(
    gateway: &NativeWslcGateway,
    command: &CommandSpec,
    cancellation: &CancellationToken,
    lines: &dyn CommandLineSink,
    sink: &dyn TransferProgressSink,
) -> DomainResult<()> {
    let output = match gateway.runner.run_streaming(command, cancellation, lines) {
        Ok(output) => output,
        Err(error) => {
            if let Some(context) = error.diagnostic() {
                sink.diagnostic(context.clone())?;
            }
            return Err(error);
        }
    };
    let context = crate::command::output_context(command, &output, CommandEngine::Wslc);
    sink.diagnostic(context.clone())?;
    if output.exit_code() != Some(0) {
        let kind = classify_failure(&String::from_utf8_lossy(output.stderr()))
            .map_or(ErrorKind::CommandFailed, WslcFailure::error_kind);
        return Err(DomainError::new(kind).with_diagnostic(context));
    }
    Ok(())
}
