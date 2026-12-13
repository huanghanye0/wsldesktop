use crate::{
    coordinator::AppCoordinator,
    events::StoreEvent,
    refresh::{RefreshEpoch, RefreshState},
};
use gpui_kit::{App, Context, Entity, EventEmitter, Window};
use std::collections::{BTreeMap, BTreeSet};
use wsldesktop_core::{
    diagnostic::CommandOrigin,
    error::{DomainError, DomainResult, ErrorKind},
    migration::{MigrationId, MigrationStage, MigrationTransaction},
    persistence::MigrationJournal,
    ports::WslSnapshot,
    wsl::WslCapabilities,
};

mod details;
pub(crate) mod dialog;
mod install_dialog;
mod migration_dialog;
mod migration_workflow;
mod view;
mod workflow;

pub(crate) use details::{DetailsRequested, DistroDetailsView, DistroListRequested};
pub(crate) use install_dialog::{InstallRequested, open_install_dialog};
pub(crate) use migration_dialog::recovery_banner;
pub use migration_workflow::MigrationRequest;
pub use view::WslView;

pub(crate) fn open_shutdown_dialog(
    coordinator: Entity<AppCoordinator>,
    window: &mut Window,
    cx: &mut App,
) {
    dialog::open_dialog(coordinator, dialog::DialogAction::Shutdown, window, cx);
}

#[derive(Default)]
pub struct WslStore {
    refresh: RefreshState<WslSnapshot>,
    migrations: Vec<MigrationTransaction>,
    actions: BTreeSet<String>,
    global_action: bool,
    action_error: Option<DomainError>,
    warnings: BTreeMap<String, DomainError>,
    migration_scan_error: Option<DomainError>,
    damaged_migration_record: bool,
    migration_scanned: bool,
    archived_before_scan: BTreeSet<String>,
}
impl EventEmitter<StoreEvent> for WslStore {}

impl WslStore {
    pub fn has_snapshot(&self) -> bool {
        self.refresh.has_snapshot()
    }
    pub fn is_action_pending(&self, name: &str) -> bool {
        self.global_action || self.actions.contains(name)
    }
    pub fn action_error(&self) -> Option<&DomainError> {
        self.action_error.as_ref()
    }
    pub fn warnings(&self) -> impl Iterator<Item = &DomainError> {
        self.warnings.values()
    }
    pub fn snapshot(&self) -> &WslSnapshot {
        self.refresh.snapshot()
    }
    pub fn error(&self) -> Option<&DomainError> {
        self.refresh.error().or(self.snapshot().diagnostic.as_ref())
    }
    pub fn capabilities(&self) -> WslCapabilities {
        WslCapabilities::from_version(self.snapshot().version.as_deref())
    }
    pub fn is_refreshing(&self) -> bool {
        self.refresh.is_in_flight()
    }
    pub fn migrations(&self) -> &[MigrationTransaction] {
        &self.migrations
    }
    pub fn migration_scan_error(&self) -> Option<&DomainError> {
        self.migration_scan_error.as_ref()
    }
    pub fn has_damaged_migration_record(&self) -> bool {
        self.damaged_migration_record
    }
    pub fn is_migration_available(&self, name: &str) -> bool {
        self.migration_scanned
            && self.migration_scan_error.is_none()
            && !self.damaged_migration_record
            && !self.migrations.iter().any(|tx| {
                tx.distro_name.eq_ignore_ascii_case(name)
                    || tx.destination_name().eq_ignore_ascii_case(name)
            })
    }

    fn set_action(
        &mut self,
        name: Option<&str>,
        pending: bool,
        error: Option<DomainError>,
        cx: &mut Context<Self>,
    ) {
        match (name, pending) {
            (Some(name), true) => {
                self.actions.insert(name.into());
            }
            (Some(name), false) => {
                self.actions.remove(name);
            }
            (None, pending) => self.global_action = pending,
        }
        self.action_error = error;
        cx.notify();
    }
    pub(crate) fn begin_action(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        self.set_action(name, true, None, cx);
    }
    pub(crate) fn finish_action(
        &mut self,
        name: Option<&str>,
        error: Option<DomainError>,
        cx: &mut Context<Self>,
    ) {
        self.set_action(name, false, error, cx);
    }
    pub(crate) fn record_warning(&mut self, error: DomainError, cx: &mut Context<Self>) {
        if let ErrorKind::SparseRestoreFailed { distro } = error.kind() {
            self.warnings.insert(distro.clone(), error);
            cx.notify();
        }
    }

    fn emit_refresh(epoch: Option<RefreshEpoch>, origin: CommandOrigin, cx: &mut Context<Self>) {
        if let Some(epoch) = epoch {
            cx.emit(StoreEvent::RefreshWsl(epoch, origin));
        }
    }
    pub fn poll_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.refresh.is_in_flight() {
            Self::emit_refresh(self.refresh.request(), CommandOrigin::BackgroundProbe, cx);
        }
    }
    pub fn request_refresh(&mut self, cx: &mut Context<Self>) {
        Self::emit_refresh(self.refresh.request(), CommandOrigin::UserOperation, cx);
    }
    pub(crate) fn refresh_after_start(&mut self, cx: &mut Context<Self>) {
        Self::emit_refresh(
            self.refresh.request_fresh(),
            CommandOrigin::UserOperation,
            cx,
        );
    }

    pub(crate) fn apply_migration_journal(
        &mut self,
        result: DomainResult<MigrationJournal>,
        cx: &mut Context<Self>,
    ) {
        self.migration_scanned = true;
        match result {
            Ok(journal) => {
                self.damaged_migration_record = !journal.warnings().is_empty();
                for tx in journal.transactions() {
                    if !self.archived_before_scan.contains(tx.id.as_str())
                        && !self.migrations.iter().any(|existing| existing.id == tx.id)
                    {
                        self.migrations.push(tx.clone());
                    }
                }
            }
            Err(error) => self.migration_scan_error = Some(error),
        }
        self.archived_before_scan.clear();
        cx.notify();
    }
    pub(crate) fn archive_migration(&mut self, id: &MigrationId, cx: &mut Context<Self>) {
        if !self.migration_scanned {
            self.archived_before_scan.insert(id.as_str().into());
        }
        self.migrations
            .retain(|tx| tx.id != *id || tx.stage != MigrationStage::Completed);
        cx.notify();
    }
    pub fn set_migrations(
        &mut self,
        migrations: Vec<MigrationTransaction>,
        cx: &mut Context<Self>,
    ) {
        if self.migrations != migrations {
            self.migrations = migrations;
            cx.notify();
        }
    }
    pub fn apply_snapshot(
        &mut self,
        epoch: RefreshEpoch,
        result: DomainResult<WslSnapshot>,
        cx: &mut Context<Self>,
    ) {
        let had_snapshot = self.refresh.has_snapshot();
        if self.refresh.apply(epoch, result) || !had_snapshot && self.refresh.has_snapshot() {
            cx.notify();
            cx.emit(StoreEvent::WslSnapshotChanged);
        }
    }
    pub(crate) fn complete_refresh(&mut self, epoch: RefreshEpoch) -> bool {
        self.refresh.complete(epoch)
    }
}
