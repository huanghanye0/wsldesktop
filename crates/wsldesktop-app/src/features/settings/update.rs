use super::{UpdateCheckState, UpdateInstallState};
use crate::{
    coordinator::{AppCoordinator, CoordinatorEvent, WorkerMessage, timestamp},
    io::{catch_domain, send_named_io},
    services::AppServices,
};
use async_channel::Sender;
use gpui_kit::{Context, Task, WindowId};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{
        CancellationToken, ReleaseInfo, UpdateDownloadOutcome, UpdateDownloadRequest,
        UpdateInstallMode, UpdateProgressSink, UpdateRequest,
    },
    settings::AppSettings,
};

struct ChannelProgressSink {
    revision: u64,
    sender: Sender<WorkerMessage>,
    last_sent: Mutex<Option<Instant>>,
}

impl UpdateProgressSink for ChannelProgressSink {
    fn progress(&self, transferred_bytes: u64, total_bytes: Option<u64>) {
        let now = Instant::now();
        let complete = total_bytes.is_some_and(|total| transferred_bytes >= total);
        let mut last = self
            .last_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let should_send = complete
            || last.is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(100));
        if should_send {
            *last = Some(now);
            let _ = self.sender.try_send(WorkerMessage::UpdateDownloadProgress {
                revision: self.revision,
                transferred_bytes,
                total_bytes,
            });
        }
    }
}

pub(crate) struct UpdateChecks {
    window_open: bool,
    window_id: Option<WindowId>,
    ready: bool,
    initial_pending: bool,
    revision: u64,
    in_flight: Option<u64>,
    download_revision: u64,
    download_in_flight: Option<u64>,
    download_cancel: Option<CancellationToken>,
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
            download_revision: 0,
            download_in_flight: None,
            download_cancel: None,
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

    fn bump_download_revision(&mut self) -> u64 {
        self.download_revision = self
            .download_revision
            .checked_add(1)
            .expect("update download revisions exhausted");
        self.download_revision
    }
}

pub(crate) fn preferred_install_mode(services: &AppServices) -> UpdateInstallMode {
    if services.data_dir().is_portable() {
        UpdateInstallMode::Portable
    } else {
        UpdateInstallMode::Installer
    }
}

pub(crate) fn has_downloadable_asset(release: &ReleaseInfo, mode: UpdateInstallMode) -> bool {
    match mode {
        UpdateInstallMode::Installer => release.installer_asset.is_some(),
        UpdateInstallMode::Portable => release.portable_asset.is_some(),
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

    pub fn start_update_install(&mut self, release: ReleaseInfo, cx: &mut Context<Self>) {
        if self.update_checks.download_in_flight.is_some() {
            return;
        }
        let services = cx.global::<AppServices>();
        let mode = preferred_install_mode(services);
        if !has_downloadable_asset(&release, mode) {
            return;
        }
        let total_bytes = match mode {
            UpdateInstallMode::Installer => release.installer_asset.as_ref().and_then(|a| a.size),
            UpdateInstallMode::Portable => release.portable_asset.as_ref().and_then(|a| a.size),
        };
        let checker = services.updates().clone();
        let data_dir = services.data_dir().path().to_owned();
        let store = self.stores().settings().clone();
        let locale_tag = store.read(cx).locale().tag().to_owned();
        let version = release.version.clone();
        let revision = self.update_checks.bump_download_revision();
        let cancellation = CancellationToken::default();
        self.update_checks.download_in_flight = Some(revision);
        self.update_checks.download_cancel = Some(cancellation.clone());
        store.update(cx, |store, cx| {
            store.set_update_install(
                UpdateInstallState::Downloading {
                    version: version.clone(),
                    transferred_bytes: 0,
                    total_bytes,
                },
                cx,
            );
        });
        let request = UpdateDownloadRequest::new(release, mode, locale_tag, data_dir);
        let progress_sender = self.worker_sender();
        let finished_version = version.clone();
        if send_named_io("update-download", &self.worker_sender(), move || {
            let sink = ChannelProgressSink {
                revision,
                sender: progress_sender,
                last_sent: Mutex::new(None),
            };
            let result =
                catch_domain(|| checker.download_and_install(&request, &cancellation, &sink));
            WorkerMessage::UpdateDownloadFinished {
                revision,
                version: finished_version,
                result,
            }
        })
        .is_err()
        {
            self.apply_update_download_finished(
                revision,
                version,
                Err(DomainError::new(ErrorKind::CommandFailed)),
                cx,
            );
        }
    }

    pub fn cancel_update_install(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = self.update_checks.download_cancel.take() {
            token.cancel();
        }
        if self.update_checks.download_in_flight.take().is_some() {
            self.update_checks.bump_download_revision();
            self.stores().settings().clone().update(cx, |store, cx| {
                store.set_update_install(UpdateInstallState::Idle, cx);
            });
        }
    }

    pub(crate) fn apply_update_download_progress(
        &mut self,
        revision: u64,
        transferred_bytes: u64,
        total_bytes: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.update_checks.download_in_flight != Some(revision) {
            return;
        }
        self.stores().settings().clone().update(cx, |store, cx| {
            if let UpdateInstallState::Downloading { version, .. } = store.update_install().clone()
            {
                store.set_update_install(
                    UpdateInstallState::Downloading {
                        version,
                        transferred_bytes,
                        total_bytes,
                    },
                    cx,
                );
            }
        });
    }

    pub(crate) fn apply_update_download_finished(
        &mut self,
        revision: u64,
        version: String,
        result: DomainResult<UpdateDownloadOutcome>,
        cx: &mut Context<Self>,
    ) {
        if self.update_checks.download_in_flight != Some(revision) {
            return;
        }
        self.update_checks.download_in_flight = None;
        self.update_checks.download_cancel = None;
        let store = self.stores().settings().clone();
        match result {
            Ok(UpdateDownloadOutcome::InstallerLaunched) => {
                store.update(cx, |store, cx| {
                    store.set_update_install(UpdateInstallState::Launched { version }, cx);
                });
            }
            Ok(UpdateDownloadOutcome::PortableReadyToRestart) => {
                store.update(cx, |store, cx| {
                    store.set_update_install(UpdateInstallState::Restarting { version }, cx);
                });
                if let Ok(executable) = std::env::current_exe() {
                    cx.global::<AppServices>()
                        .request_portable_relaunch(executable);
                }
                cx.emit(CoordinatorEvent::RestartForUpdate);
            }
            Err(error) if error.kind() == &ErrorKind::Cancelled => {
                store.update(cx, |store, cx| {
                    store.set_update_install(UpdateInstallState::Idle, cx);
                });
            }
            Err(error) => {
                store.update(cx, |store, cx| {
                    store.set_update_install(UpdateInstallState::Failed(error), cx);
                });
            }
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
        let (state, prompt_release, clear_skip) = match result {
            Ok(Some(release)) if !release.is_prerelease || request.include_prerelease => {
                let clear = manual
                    && preferences.skipped_version.as_deref() == Some(release.version.as_str());
                let prompt = manual.then(|| release.clone());
                (
                    UpdateCheckState::Available(Box::new(release)),
                    prompt,
                    clear,
                )
            }
            Ok(_) => (UpdateCheckState::UpToDate, None, false),
            Err(error) if manual => (UpdateCheckState::Failed(error), None, false),
            Err(_) => (self.update_checks.previous.clone(), None, false),
        };
        store.update(cx, |store, cx| {
            if clear_skip {
                store.update_preferences(|p| p.skipped_version = None, cx);
            }
            store.set_update_check(state, cx);
        });
        if let Some(release) = prompt_release {
            cx.emit(CoordinatorEvent::ShowUpdateDialog(Box::new(release)));
        }
    }
}
