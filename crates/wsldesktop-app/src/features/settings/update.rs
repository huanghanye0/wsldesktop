use super::UpdateCheckState;
use crate::{
    coordinator::{AppCoordinator, WorkerMessage, timestamp},
    io::{catch_domain, send_named_io},
    services::AppServices,
};
use gpui_kit::{Context, Task, WindowId};
use std::time::Duration;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{ReleaseInfo, UpdateRequest},
    settings::AppSettings,
};

pub(crate) struct UpdateChecks {
    window_open: bool,
    window_id: Option<WindowId>,
    ready: bool,
    initial_pending: bool,
    revision: u64,
    in_flight: Option<u64>,
    preferences: (bool, bool),
    previous: UpdateCheckState,
    delay: Option<Task<()>>,
}

impl Default for UpdateChecks {
    fn default() -> Self {
        Self {
            window_open: false,
            window_id: None,
            ready: false,
            initial_pending: true,
            revision: 0,
            in_flight: None,
            preferences: (true, false),
            previous: UpdateCheckState::Idle,
            delay: None,
        }
    }
}

impl UpdateChecks {
    fn bump_revision(&mut self) -> u64 {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("update revisions exhausted");
        self.revision
    }
}

impl AppCoordinator {
    pub(crate) fn schedule_update_check(&mut self, cx: &mut Context<Self>) {
        let preferences = self.stores().settings().read(cx).preferences();
        self.update_checks.preferences = (
            preferences.update_check_enabled,
            preferences.include_prerelease,
        );
        self.update_checks.delay = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.update_checks.ready = true;
                this.request_update_check(false, cx);
            });
        }));
    }

    pub fn set_update_window_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.update_checks.window_open = open;
        if open {
            self.request_update_check(false, cx);
        }
    }

    pub(crate) fn set_update_window_visibility(
        &mut self,
        id: WindowId,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_checks.window_id = Some(id);
        self.set_update_window_open(open, cx);
    }

    pub(crate) fn close_update_window(&mut self, id: WindowId, cx: &mut Context<Self>) {
        if self.update_checks.window_id == Some(id) {
            self.update_checks.window_id = None;
            self.set_update_window_open(false, cx);
        }
    }

    pub fn request_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        let store = self.stores().settings().clone();
        let preferences = store.read(cx).preferences();
        if !preferences.update_check_enabled
            || !self.update_checks.window_open
            || self.update_checks.in_flight.is_some()
            || (!manual
                && (!self.update_checks.ready
                    || (!self.update_checks.initial_pending
                        && preferences.last_update_check_at.is_some_and(|last| {
                            timestamp().saturating_sub(last) < 24 * 60 * 60 * 1000
                        }))))
        {
            return;
        }
        let mut request = UpdateRequest::default();
        request.current_version = env!("CARGO_PKG_VERSION").into();
        request.include_prerelease = preferences.include_prerelease;
        self.update_checks.initial_pending = false;
        let revision = self.update_checks.bump_revision();
        self.update_checks.in_flight = Some(revision);
        self.update_checks.previous = store.read(cx).update_check().clone();
        store.update(cx, |store, cx| {
            store.set_update_check(UpdateCheckState::Checking, cx);
            store.update_preferences(|p| p.last_update_check_at = Some(timestamp()), cx);
        });
        let checker = cx.global::<AppServices>().updates().clone();
        let sent_request = request.clone();
        if send_named_io("update-check", &self.worker_sender(), move || {
            WorkerMessage::UpdateChecked {
                revision,
                result: catch_domain(|| checker.check(&sent_request)),
                request: sent_request,
                manual,
            }
        })
        .is_err()
        {
            self.apply_update_check(
                revision,
                request,
                manual,
                Err(DomainError::new(ErrorKind::CommandFailed)),
                cx,
            );
        }
    }

    pub(crate) fn apply_update_preferences(
        &mut self,
        preferences: &AppSettings,
        cx: &mut Context<Self>,
    ) {
        let options = (
            preferences.update_check_enabled,
            preferences.include_prerelease,
        );
        if options != self.update_checks.preferences {
            self.update_checks.preferences = options;
            self.update_checks.bump_revision();
            self.stores().settings().clone().update(cx, |store, cx| {
                store.set_update_check(UpdateCheckState::Idle, cx)
            });
        }
    }

    pub(crate) fn apply_update_check(
        &mut self,
        revision: u64,
        request: UpdateRequest,
        manual: bool,
        result: DomainResult<Option<ReleaseInfo>>,
        cx: &mut Context<Self>,
    ) {
        if self.update_checks.in_flight != Some(revision) {
            return;
        }
        self.update_checks.in_flight = None;
        let store = self.stores().settings().clone();
        let preferences = store.read(cx).preferences();
        if revision != self.update_checks.revision
            || !preferences.update_check_enabled
            || request.include_prerelease != preferences.include_prerelease
        {
            return;
        }
        let state = match result {
            Ok(Some(release)) if !release.is_prerelease || request.include_prerelease => {
                UpdateCheckState::Available(release)
            }
            Ok(_) => UpdateCheckState::UpToDate,
            Err(error) if manual => UpdateCheckState::Failed(error),
            Err(_) => self.update_checks.previous.clone(),
        };
        store.update(cx, |store, cx| store.set_update_check(state, cx));
    }
}
