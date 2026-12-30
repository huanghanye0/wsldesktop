// Application state mirror owned by TSX; domain state is owned by Rust Backend.
import { batch, signal } from "nsh";
import { Backend } from "wsldesktop-native";
import type {
  AppSettings,
  CommandLogSummary,
  HostStatus,
  TaskRecord,
  TelemetrySnapshot,
  WslSnapshot,
  WslcResource,
  WslcSnapshot,
} from "wsldesktop-native";

/** Backend singleton shared by all screens. */
export const backend = new Backend();

/** Mirror of Rust-owned settings. */
export const settings = signal<AppSettings | null>(null);

/** Mirror of the Rust WSL snapshot. */
export const wsl = signal<WslSnapshot | null>(null);

/** Mirror of the Rust WSLC snapshot. */
export const wslc = signal<WslcSnapshot | null>(null);

/** Mirror of the Rust task queue and history. */
export const tasks = signal<TaskRecord[]>([]);

/** Mirror of the Rust redacted command log. */
export const commandLog = signal<CommandLogSummary[]>([]);

/** Latest telemetry snapshot sampled by the Overview page. */
export const telemetry = signal<TelemetrySnapshot | null>(null);

/** Cached host status (autostart, crash logs, data dir, version). */
export const hostStatus = signal<HostStatus | null>(null);

/** Cached WSLC resources for the active session. */
export const wslcResources = signal<WslcResource[]>([]);

/** Whether the app finished initial backend loading. */
export const ready = signal(false);

/** Whether the main window currently has keyboard focus. */
export const windowFocused = signal(true);

/** Last error encountered during a global refresh. */
export const refreshError = signal<string | null>(null);

/** Updates the settings mirror. */
export function setSettings(next: AppSettings): void {
  settings.set(next);
}

/** Updates the WSL snapshot mirror. */
export function setWsl(next: WslSnapshot): void {
  wsl.set(next);
}

/** Updates the WSLC snapshot mirror. */
export function setWslc(next: WslcSnapshot): void {
  wslc.set(next);
}

/** Updates the task list mirror. */
export function setTasks(next: TaskRecord[]): void {
  tasks.set(next);
}

/** Updates the command log mirror. */
export function setCommandLog(next: CommandLogSummary[]): void {
  commandLog.set(next);
}

/** Updates the WSLC resources mirror. */
export function setWslcResources(next: WslcResource[]): void {
  wslcResources.set(next);
}

/** Updates the host status mirror. */
export function setHostStatus(next: HostStatus): void {
  hostStatus.set(next);
}

/** Batches multiple mirror updates from a callback. */
export function applyMirrorBatch(fn: () => void): void {
  batch(fn);
}

/** Resets all mirrored state before a fresh backend initialization (also isolates test apps). */
export function resetMirrorState(): void {
  batch(() => {
    settings.set(null);
    wsl.set(null);
    wslc.set(null);
    tasks.set([]);
    commandLog.set([]);
    telemetry.set(null);
    hostStatus.set(null);
    wslcResources.set([]);
    ready.set(false);
    windowFocused.set(true);
    refreshError.set(null);
  });
}

/** Returns active (queued/running/cancelling) tasks. */
export function activeTasks(): TaskRecord[] {
  return tasks().filter(
    (t) => t.state === "queued" || t.state === "running" || t.state === "cancelling",
  );
}

/** Returns true when any active task is non-interruptible. */
export function hasNonInterruptibleTask(): boolean {
  return activeTasks().some(
    (t) => t.cancellation === "nonInterruptible" && (t.state === "running" || t.state === "queued"),
  );
}

/** Saves settings through the backend and updates the mirror. */
export async function persistSettings(next: AppSettings): Promise<AppSettings> {
  const saved = await backend.saveSettings(next);
  settings.set(saved);
  return saved;
}

let settingsWriteQueue: Promise<unknown> = Promise.resolve();

/** Patches settings by merging a partial update and persisting; writes run in order. */
export function patchSettings(patch: Partial<AppSettings>): Promise<AppSettings | null> {
  const run = async (): Promise<AppSettings | null> => {
    const current = settings();
    if (!current) return null;
    const next: AppSettings = { ...current, ...patch };
    return persistSettings(next);
  };
  const result = settingsWriteQueue.then(run, run);
  settingsWriteQueue = result.catch(() => null);
  return result;
}

/** Refreshes WSL, WSLC, tasks, command log, and host status in parallel. */
export async function refreshAll(): Promise<void> {
  refreshError.set(null);
  try {
    const [wslSnap, wslcSnap, taskList, cmds, host] = await Promise.all([
      backend.refreshWsl(),
      backend.refreshWslc(),
      backend.tasks(),
      backend.commandLog(),
      backend.hostStatus(),
    ]);
    batch(() => {
      wsl.set(wslSnap);
      wslc.set(wslcSnap);
      tasks.set(taskList);
      commandLog.set(cmds);
      hostStatus.set(host);
    });
  } catch (err) {
    refreshError.set(err instanceof Error ? err.message : String(err));
  }
}

/** Subscribes to all backend change callbacks; returns a combined cleanup function. */
export function subscribeBackend(): () => void {
  const stops: (() => void)[] = [];
  stops.push(
    backend.onSettingsChange((s) => {
      settings.set(s);
    }),
  );
  stops.push(
    backend.onWslChange((s) => {
      wsl.set(s);
    }),
  );
  stops.push(
    backend.onWslcChange((s) => {
      wslc.set(s);
    }),
  );
  stops.push(
    backend.onTasksChange((list) => {
      tasks.set(list);
    }),
  );
  stops.push(
    backend.onCommandLogChange((list) => {
      commandLog.set(list);
    }),
  );
  return () => {
    for (const stop of stops) {
      try {
        stop();
      } catch {
        // Cleanup must never throw during teardown.
      }
    }
  };
}
