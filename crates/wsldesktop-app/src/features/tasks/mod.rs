use crate::events::StoreEvent;
use gpui_kit::{Context, EventEmitter};
use std::collections::{BTreeMap, BTreeSet};
use wsldesktop_core::{
    error::DomainError,
    log_ring::TaskLogRing,
    task::{TaskId, TaskRecord},
    task_engine::TaskEngine,
};
pub(crate) mod autostart;
mod command_log;
pub(crate) mod diagnostics;
pub(crate) use command_log::CommandLogView;
pub(crate) use diagnostics::{copy_diagnostic_in, notify_error, open_error_details};
pub mod view;
pub mod worker;

pub struct TaskCenterStore {
    historical_ids: BTreeSet<TaskId>,
    pub(crate) engine: TaskEngine,
    logs: BTreeMap<TaskId, TaskLogRing>,
    published: Vec<TaskRecord>,
    persistence_error: Option<DomainError>,
    action_error: Option<DomainError>,
}
impl EventEmitter<StoreEvent> for TaskCenterStore {}

impl TaskCenterStore {
    pub fn new(engine: TaskEngine) -> Self {
        let published = engine.records();
        Self {
            historical_ids: published.iter().map(|record| record.id).collect(),
            engine,
            logs: BTreeMap::new(),
            published,
            persistence_error: None,
            action_error: None,
        }
    }
    pub fn records(&self) -> &[TaskRecord] {
        &self.published
    }
    pub fn is_current_session_task(&self, id: TaskId) -> bool {
        !self.historical_ids.contains(&id) && self.published.iter().any(|record| record.id == id)
    }
    pub fn log(&self, id: TaskId) -> Option<&TaskLogRing> {
        self.logs.get(&id)
    }
    pub fn persistence_error(&self) -> Option<&DomainError> {
        self.persistence_error.as_ref()
    }
    pub fn action_error(&self) -> Option<&DomainError> {
        self.action_error.as_ref()
    }
    pub(crate) fn set_action_error(&mut self, error: Option<DomainError>, cx: &mut Context<Self>) {
        if self.action_error != error {
            self.action_error = error;
            cx.notify();
        }
    }
    pub fn is_quit_blocked(&self) -> bool {
        self.engine.is_quit_blocked()
    }
    pub fn request_cancel(&self, id: TaskId, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::CancelTask(id));
    }
    pub(crate) fn publish(&mut self, cx: &mut Context<Self>) {
        let records = self.engine.records();
        if self.published == records {
            return;
        }
        self.published = records;
        self.logs
            .retain(|id, _| self.published.iter().any(|record| record.id == *id));
        cx.notify();
        cx.emit(StoreEvent::TasksChanged);
    }
    pub(crate) fn append_logs(
        &mut self,
        logs: BTreeMap<TaskId, TaskLogRing>,
        cx: &mut Context<Self>,
    ) {
        if logs.is_empty() {
            return;
        }
        for (id, ring) in logs {
            if self.engine.record(id).is_none() {
                continue;
            }
            let destination = self.logs.entry(id).or_default();
            for line in ring.lines() {
                destination.append(line);
            }
        }
        cx.notify();
    }
    pub(crate) fn set_persistence_error(
        &mut self,
        error: Option<DomainError>,
        cx: &mut Context<Self>,
    ) {
        if self.persistence_error != error {
            self.persistence_error = error;
            cx.notify();
        }
    }
}
