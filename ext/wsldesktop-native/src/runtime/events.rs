//! Engine-thread UI listener table, event dispatch pump, and subscription helpers.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_channel::Sender;
use nsh_core::prelude::*;

use crate::api::{
    AppSettings, CommandLogSummary, StreamMessage, TaskRecord, WslSnapshot, WslcSnapshot,
};
use crate::runtime::state::{AppState, UiEvent};
use crate::wslc::stream;

#[derive(Default)]
struct ListenerTable {
    next_id: u64,
    settings: Vec<(u64, Callback<AppSettings>)>,
    wsl: Vec<(u64, Callback<WslSnapshot>)>,
    wslc: Vec<(u64, Callback<WslcSnapshot>)>,
    tasks: Vec<(u64, Callback<Vec<TaskRecord>>)>,
    commands: Vec<(u64, Callback<Vec<CommandLogSummary>>)>,
    streams: HashMap<u64, Callback<StreamMessage>>,
    stream_stops: HashMap<u64, Arc<AtomicBool>>,
    pump_task: Option<Spawned<()>>,
}

thread_local! {
    static LISTENERS: RefCell<HashMap<u64, ListenerTable>> = RefCell::new(HashMap::new());
}

fn next_listener_id(instance_id: u64) -> u64 {
    LISTENERS.with(|map| {
        let mut guard = map.borrow_mut();
        let entry = guard.entry(instance_id).or_default();
        entry.next_id += 1;
        entry.next_id
    })
}

type ListenerSlot<T> = fn(&mut ListenerTable) -> &mut Vec<(u64, Callback<T>)>;

fn subscribe<T: 'static>(instance_id: u64, slot: ListenerSlot<T>, listener: Callback<T>) -> Stop {
    let id = next_listener_id(instance_id);
    LISTENERS.with(|map| {
        slot(map.borrow_mut().entry(instance_id).or_default()).push((id, listener));
    });
    Stop::new(move || {
        LISTENERS.with(|map| {
            if let Some(table) = map.borrow_mut().get_mut(&instance_id) {
                slot(table).retain(|(entry_id, _)| *entry_id != id);
            }
        });
    })
}

/// Subscribes to settings snapshot updates.
pub fn subscribe_settings(instance_id: u64, listener: Callback<AppSettings>) -> Stop {
    subscribe(instance_id, |table| &mut table.settings, listener)
}

/// Subscribes to WSL snapshot updates.
pub fn subscribe_wsl(instance_id: u64, listener: Callback<WslSnapshot>) -> Stop {
    subscribe(instance_id, |table| &mut table.wsl, listener)
}

/// Subscribes to WSLC snapshot updates.
pub fn subscribe_wslc(instance_id: u64, listener: Callback<WslcSnapshot>) -> Stop {
    subscribe(instance_id, |table| &mut table.wslc, listener)
}

/// Subscribes to task queue/history updates.
pub fn subscribe_tasks(instance_id: u64, listener: Callback<Vec<TaskRecord>>) -> Stop {
    subscribe(instance_id, |table| &mut table.tasks, listener)
}

/// Subscribes to command log updates.
pub fn subscribe_commands(instance_id: u64, listener: Callback<Vec<CommandLogSummary>>) -> Stop {
    subscribe(instance_id, |table| &mut table.commands, listener)
}

fn insert_stream(instance_id: u64, listener: Callback<StreamMessage>) -> u64 {
    let stream_id = AppState::next_stream_id();
    LISTENERS.with(|map| {
        map.borrow_mut()
            .entry(instance_id)
            .or_default()
            .streams
            .insert(stream_id, listener);
    });
    stream_id
}

/// Registers a stream callback for the integrated terminal session; returns its stream ID.
pub fn register_stream(instance_id: u64, listener: Callback<StreamMessage>) -> u64 {
    insert_stream(instance_id, listener)
}

/// Removes a registered stream callback.
pub fn remove_stream(instance_id: u64, stream_id: u64) {
    LISTENERS.with(|map| {
        if let Some(table) = map.borrow_mut().get_mut(&instance_id) {
            table.streams.remove(&stream_id);
        }
    });
}

/// Subscribes to a batched WSLC subprocess stream (`logs --follow` or `events`).
pub fn subscribe_wslc_stream(
    instance_id: u64,
    tx: Sender<UiEvent>,
    args: Vec<String>,
    listener: Callback<StreamMessage>,
) -> Stop {
    let stream_id = insert_stream(instance_id, listener);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = stop_flag.clone();
    LISTENERS.with(|map| {
        map.borrow_mut()
            .entry(instance_id)
            .or_default()
            .stream_stops
            .insert(stream_id, stop_flag.clone());
    });
    let emit_tx = tx.clone();
    if let Err(err) = stream::spawn_wslc_stream(args, stop_bg, move |message| {
        let is_exit = message.kind == "exit";
        let _ = emit_tx.try_send(UiEvent::Stream { stream_id, message });
        if is_exit {
            let _ = emit_tx.try_send(UiEvent::StreamClosed { stream_id });
        }
    }) {
        let _ = tx.try_send(UiEvent::Stream {
            stream_id,
            message: StreamMessage {
                kind: "error".to_owned(),
                data: Some(err),
                lines: None,
                code: None,
            },
        });
        let _ = tx.try_send(UiEvent::StreamClosed { stream_id });
    }
    Stop::new(move || {
        stop_flag.store(true, Ordering::SeqCst);
        remove_stream(instance_id, stream_id);
        LISTENERS.with(|map| {
            if let Some(table) = map.borrow_mut().get_mut(&instance_id) {
                table.stream_stops.remove(&stream_id);
            }
        });
    })
}

fn dispatch_ui_event(state: &Arc<AppState>, event: UiEvent) {
    LISTENERS.with(|map| {
        let mut guard = map.borrow_mut();
        let Some(table) = guard.get_mut(&state.instance_id) else {
            return;
        };
        match event {
            UiEvent::SettingsDirty => {
                if !table.settings.is_empty()
                    && let Ok(s) = state.settings.lock()
                {
                    let snap = s.clone();
                    for (_, cb) in &table.settings {
                        cb.post(snap.clone());
                    }
                }
            }
            UiEvent::WslDirty => {
                if !table.wsl.is_empty()
                    && let Ok(s) = state.wsl.lock()
                {
                    let snap = s.clone();
                    for (_, cb) in &table.wsl {
                        cb.post(snap.clone());
                    }
                }
            }
            UiEvent::WslcDirty => {
                if !table.wslc.is_empty()
                    && let Ok(s) = state.wslc.lock()
                {
                    let snap = s.clone();
                    for (_, cb) in &table.wslc {
                        cb.post(snap.clone());
                    }
                }
            }
            UiEvent::TasksDirty => {
                if !table.tasks.is_empty() {
                    let snap = state.tasks.snapshot();
                    for (_, cb) in &table.tasks {
                        cb.post(snap.clone());
                    }
                }
            }
            UiEvent::CommandLogDirty => {
                if !table.commands.is_empty() {
                    let snap = state.command_log.snapshot();
                    for (_, cb) in &table.commands {
                        cb.post(snap.clone());
                    }
                }
            }
            UiEvent::Stream { stream_id, message } => {
                if let Some(cb) = table.streams.get(&stream_id) {
                    cb.post(message);
                }
            }
            UiEvent::StreamClosed { stream_id } => {
                table.streams.remove(&stream_id);
            }
        }
    });
}

pub(crate) fn ensure_engine_pump(state: &Arc<AppState>) {
    if state.pump_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = state.clone();
    let rx = state.ui_rx.clone();
    let instance_id = state.instance_id;
    // The pump must outlive the init() call, so it runs under a detached owner.
    let task = nsh_core::prelude::Owner::detached().run(|| {
        spawn(async move {
            while let Ok(event) = rx.recv().await {
                dispatch_ui_event(&st, event);
            }
        })
    });
    LISTENERS.with(|map| {
        map.borrow_mut().entry(instance_id).or_default().pump_task = Some(task);
    });
}

/// Cancels the pump task and drops every listener registered for an instance.
pub fn detach_instance(instance_id: u64) {
    LISTENERS.with(|map| {
        if let Some(mut table) = map.borrow_mut().remove(&instance_id) {
            for (_, stop) in table.stream_stops.drain() {
                stop.store(true, Ordering::SeqCst);
            }
            if let Some(task) = table.pump_task.take() {
                task.cancel();
            }
        }
    });
}
