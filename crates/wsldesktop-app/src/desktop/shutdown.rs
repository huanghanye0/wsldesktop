use super::{DesktopRuntime, read_window_state, recv_domain};
use crate::{io::spawn_io, services::AppServices};
use async_channel::Receiver;
use gpui_kit::Context;
use gpui_kit::component::{WindowExt, notification::Notification};
use wsldesktop_adapters::instance::ShutdownCall;
use wsldesktop_core::instance::ShutdownOutcome;
use wsldesktop_ui::tr;

impl DesktopRuntime {
    pub fn bind_shutdown(&mut self, requests: Receiver<ShutdownCall>, cx: &mut Context<Self>) {
        self.spawn_receiver(requests, Self::shutdown_for_upgrade, cx);
    }

    fn shutdown_blocker(&self, cx: &gpui_kit::App) -> Option<ShutdownOutcome> {
        let stores = self.coordinator.read(cx).stores();
        if stores.tasks().read(cx).is_quit_blocked() {
            Some(ShutdownOutcome::NonInterruptible)
        } else if self.view_matches(cx, |view, _| view.has_unsaved_changes()) {
            Some(ShutdownOutcome::DirtyDraft)
        } else if self.has_active_tasks(cx)
            || !cx.global::<AppServices>().locks().holders().is_empty()
        {
            Some(ShutdownOutcome::ActiveTasks)
        } else {
            None
        }
    }

    fn refuse_upgrade(&mut self, outcome: ShutdownOutcome, cx: &mut Context<Self>) {
        self.show_and_update(cx, move |window, cx| {
            window.push_notification(
                Notification::warning(tr!(match outcome {
                    ShutdownOutcome::NonInterruptible => "settings.upgrade_blocked_task",
                    ShutdownOutcome::DirtyDraft => "settings.upgrade_blocked_draft",
                    ShutdownOutcome::ActiveTasks => "settings.upgrade_blocked_active",
                    _ => "settings.upgrade_failed",
                })),
                cx,
            );
        });
    }

    fn shutdown_for_upgrade(&mut self, request: ShutdownCall, cx: &mut Context<Self>) {
        let blocked = self.shutdown_blocker(cx).or_else(|| {
            (request.is_expired()
                || self.departure.is_some()
                || self.cancelling_for_exit
                || self.terminating)
                .then_some(ShutdownOutcome::Failed)
        });
        if let Some(outcome) = blocked {
            let _ = request.respond(outcome);
            self.refuse_upgrade(outcome, cx);
            return;
        }
        let state = match self.window {
            Some(window) => match read_window_state(window, cx) {
                Some(state) => state,
                None => {
                    let _ = request.respond(ShutdownOutcome::Failed);
                    return;
                }
            },
            None => self.state.clone(),
        };
        let snapshot = self.exit_snapshot(cx);
        let persistence = cx.global::<AppServices>().persistence().clone();
        let saved_state = state.clone();
        let window_state = spawn_io(move || persistence.save_window_state(&saved_state));
        let flush = self
            .coordinator
            .update(cx, |coordinator, cx| coordinator.flush_for_exit(cx));
        self.departure = Some(cx.spawn(async move |this, cx| {
            let result = match recv_domain(window_state).await {
                Ok(()) => recv_domain(flush).await,
                Err(error) => Err(error),
            };
            let cleanup = this.update(cx, |this, cx| {
                let changed = this.exit_snapshot_changed(&snapshot, cx)
                    || this.window_state_changed(&state, cx);
                let outcome = this.shutdown_blocker(cx).or_else(|| {
                    (result.is_err() || changed || request.is_expired())
                        .then_some(ShutdownOutcome::Failed)
                });
                if let Some(outcome) = outcome {
                    this.departure = None;
                    this.refuse_upgrade(outcome, cx);
                    return Err(outcome);
                }
                this.state = state;
                this.terminating = true;
                if let Some(window) = this.window.take() {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
                this.view = None;
                this.view_subscription = None;
                Ok(this.release_resources(cx))
            });
            let cleaned = match cleanup {
                Ok(Ok(receiver)) => receiver,
                Ok(Err(outcome)) => {
                    let _ = request.respond(outcome);
                    return;
                }
                Err(_) => {
                    let _ = request.respond(ShutdownOutcome::Failed);
                    return;
                }
            };
            let _ = cleaned.recv().await;
            let _ = request.respond(ShutdownOutcome::Completed).recv().await;
            let _ = this.update(cx, |this, cx| {
                this.departure = None;
                cx.quit();
            });
        }));
    }
}
