use crate::services::AppServices;
use gpui_kit::{Context, Task, Window};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::FilePickerRequest,
};

pub(crate) fn catch_domain<T>(work: impl FnOnce() -> DomainResult<T>) -> DomainResult<T> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)))
}

pub(crate) fn spawn_io<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> async_channel::Receiver<T> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = sender.send_blocking(work());
    });
    receiver
}

pub(crate) fn spawn_domain<T: Send + 'static>(
    work: impl FnOnce() -> DomainResult<T> + Send + 'static,
) -> async_channel::Receiver<DomainResult<T>> {
    spawn_io(move || catch_domain(work))
}

pub(crate) fn send_io<M: Send + 'static>(
    sender: &async_channel::Sender<M>,
    work: impl FnOnce() -> M + Send + 'static,
) {
    let sender = sender.clone();
    std::thread::spawn(move || {
        let _ = sender.send_blocking(work());
    });
}

pub(crate) fn send_named_io<M: Send + 'static>(
    name: &'static str,
    sender: &async_channel::Sender<M>,
    work: impl FnOnce() -> M + Send + 'static,
) -> DomainResult<()> {
    let sender = sender.clone();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = sender.send_blocking(work());
        })
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    Ok(())
}

pub(crate) fn run_in<E: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<E>,
    work: impl FnOnce() -> T + Send + 'static,
    on_done: impl FnOnce(&mut E, T, &mut Window, &mut Context<E>) + 'static,
) -> Task<()> {
    let receiver = spawn_io(work);
    cx.spawn_in(window, async move |this, cx| {
        if let Ok(value) = receiver.recv().await {
            let _ = this.update_in(cx, |this, window, cx| on_done(this, value, window, cx));
        }
    })
}

pub(crate) fn run_in_domain<E: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<E>,
    work: impl FnOnce() -> DomainResult<T> + Send + 'static,
    on_done: impl FnOnce(&mut E, DomainResult<T>, &mut Window, &mut Context<E>) + 'static,
) -> Task<()> {
    let receiver = spawn_domain(work);
    cx.spawn_in(window, async move |this, cx| {
        let result = receiver
            .recv()
            .await
            .unwrap_or_else(|_| Err(DomainError::new(ErrorKind::CommandFailed)));
        let _ = this.update_in(cx, |this, window, cx| on_done(this, result, window, cx));
    })
}

pub(crate) fn run_named_in_domain<E: 'static, T: Send + 'static>(
    name: &'static str,
    window: &mut Window,
    cx: &mut Context<E>,
    work: impl FnOnce() -> DomainResult<T> + Send + 'static,
    on_done: impl FnOnce(&mut E, DomainResult<T>, &mut Window, &mut Context<E>) + 'static,
) -> DomainResult<Task<()>> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = sender.send_blocking(catch_domain(work));
        })
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    Ok(cx.spawn_in(window, async move |this, cx| {
        if let Ok(result) = receiver.recv().await {
            let _ = this.update_in(cx, |this, window, cx| on_done(this, result, window, cx));
        }
    }))
}

pub(crate) fn pick_file_in<E: 'static>(
    request: FilePickerRequest,
    window: &mut Window,
    cx: &mut Context<E>,
    on_done: impl FnOnce(&mut E, DomainResult<Option<PathBuf>>, &mut Window, &mut Context<E>) + 'static,
) -> Task<()> {
    let host = cx.global::<AppServices>().host().clone();
    run_in_domain(window, cx, move || host.pick_file(&request), on_done)
}
