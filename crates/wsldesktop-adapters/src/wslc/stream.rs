use crate::lock_unpoisoned;
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use wsldesktop_core::{
    diagnostic::CommandEngine,
    error::{DomainError, DomainResult, ErrorKind},
    ports::{CancellationToken, CommandLineSink, CommandRunner, CommandSpec, CommandStream},
    wslc::{
        WslcFailure, WslcStreamMessage, WslcStreamRequest, WslcStreamSink, classify_failure,
        parse_events,
    },
};

struct Subscription {
    cancellation: CancellationToken,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.cancellation.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct StreamPump {
    request: WslcStreamRequest,
    sink: Arc<dyn WslcStreamSink>,
    failure: Mutex<Option<WslcFailure>>,
    cancellation: CancellationToken,
}

impl CommandLineSink for StreamPump {
    fn line(&self, stream: CommandStream, text: &str) -> DomainResult<()> {
        if stream == CommandStream::Stderr
            && let Some(failure) = classify_failure(text)
        {
            *lock_unpoisoned(&self.failure) = Some(failure);
        }
        let redacted = wsldesktop_core::diagnostic::redact_text(text);
        if self.request == WslcStreamRequest::Events && stream == CommandStream::Stdout {
            for event in parse_events(redacted.as_bytes())? {
                self.sink
                    .publish(WslcStreamMessage::Event(event), &self.cancellation)?;
            }
        } else {
            self.sink.publish(
                WslcStreamMessage::Line {
                    stream,
                    text: redacted,
                },
                &self.cancellation,
            )?;
        }
        Ok(())
    }
}

pub(super) fn start(
    runner: Arc<dyn CommandRunner>,
    command: CommandSpec,
    request: WslcStreamRequest,
    cancellation: CancellationToken,
    sink: Arc<dyn WslcStreamSink>,
) -> DomainResult<Box<dyn Send>> {
    let worker_cancel = cancellation.clone();
    let worker = thread::Builder::new()
        .name("wslc-stream".into())
        .spawn(move || {
            let pump = StreamPump {
                request,
                sink,
                failure: Mutex::new(None),
                cancellation: worker_cancel.clone(),
            };
            let result = runner
                .run_streaming(&command, &worker_cancel, &pump)
                .and_then(|output| {
                    if output.exit_code() == Some(0) {
                        return Ok(());
                    }
                    let context =
                        crate::command::output_context(&command, &output, CommandEngine::Wslc);
                    let kind = lock_unpoisoned(&pump.failure)
                        .map_or(ErrorKind::CommandFailed, WslcFailure::error_kind);
                    Err(DomainError::new(kind).with_diagnostic(context))
                });
            if !worker_cancel.is_cancelled() {
                let failure = *lock_unpoisoned(&pump.failure);
                let _ = pump.sink.publish(
                    WslcStreamMessage::Finished { result, failure },
                    &worker_cancel,
                );
            }
        })
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    Ok(Box::new(Subscription {
        cancellation,
        worker: Some(worker),
    }))
}
