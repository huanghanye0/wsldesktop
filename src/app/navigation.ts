// Navigation routes and history stack for the app shell.
import { signal } from "nsh";
import { SIDEBAR_DEFAULT_WIDTH, TERMINAL_DOCK_DEFAULT_HEIGHT } from "../lib/constants";

/** Top-level WSLC resource tabs. */
export type WslcTab = "containers" | "images" | "volumes" | "networks" | "registries";

/** Settings sections. */
export type SettingsSection =
  | "general"
  | "desktop"
  | "configuration"
  | "diagnostics"
  | "updates"
  | "about";

/** Route union for all app pages. */
export type Route =
  | { page: "overview" }
  | { page: "distros" }
  | { page: "distro"; name: string }
  | { page: "wslc"; tab: WslcTab }
  | { page: "tasks"; tab?: "active" | "commands" }
  | { page: "settings"; section?: SettingsSection };

/** Current route signal. */
export const route = signal<Route>({ page: "overview" });

/** Navigation history stack (oldest first). */
const history = signal<Route[]>([]);

/** Current history index. */
const historyIndex = signal(-1);

/** Whether the sidebar is collapsed. */
export const sidebarCollapsed = signal(false);

/** Width of the sidebar in points while expanded. */
export const sidebarWidth = signal(SIDEBAR_DEFAULT_WIDTH);

/** Whether the command palette is open. */
export const commandPaletteOpen = signal(false);

/** Whether the terminal dock is open. */
export const terminalDockOpen = signal(false);

/** Whether the terminal fills the whole content area, hiding the current page. */
export const terminalMaximized = signal(false);

/** Height of the terminal dock in points. */
export const terminalDockHeight = signal(TERMINAL_DOCK_DEFAULT_HEIGHT);

/** Container to focus when the WSLC resource list next loads. */
export const focusContainer = signal<{ session: string; id: string } | null>(null);

/** Unsaved-changes guard registered by the active configuration editor. */
export interface UnsavedGuard {
  isDirty: () => boolean;
  save: () => Promise<boolean>;
}

let unsavedGuard: UnsavedGuard | null = null;
let pendingAction: (() => void) | null = null;
let bypassGuardOnce = false;

/** Whether the unsaved-changes dialog is open. */
export const unsavedDialogOpen = signal(false);

/** Registers or clears the active unsaved-changes guard. */
export function setUnsavedGuard(guard: UnsavedGuard | null): void {
  unsavedGuard = guard;
  if (!guard) {
    pendingAction = null;
    unsavedDialogOpen.set(false);
  }
}

function runAction(action: () => void): void {
  bypassGuardOnce = true;
  try {
    action();
  } finally {
    bypassGuardOnce = false;
  }
}

/** Routes a guard-protected action, storing it when changes are unsaved. */
export function guardAction(action: () => void): boolean {
  if (!bypassGuardOnce && unsavedGuard?.isDirty()) {
    pendingAction = action;
    unsavedDialogOpen.set(true);
    return false;
  }
  action();
  return true;
}

/** Runs an action that leaves the configuration editor, prompting when changes are unsaved. */

/** Closes the unsaved-changes dialog without continuing. */
export function dismissUnsaved(): void {
  pendingAction = null;
  unsavedDialogOpen.set(false);
}

/** Discards unsaved configuration changes and continues the pending action. */
export function discardUnsaved(): void {
  const action = pendingAction;
  pendingAction = null;
  unsavedDialogOpen.set(false);
  if (action) runAction(action);
}

/** Runs the pending navigation action after a successful configuration save. */
export function completePendingUnsaved(): void {
  const action = pendingAction;
  pendingAction = null;
  unsavedDialogOpen.set(false);
  if (action) runAction(action);
}

/** Clears a pending navigation action when the save flow is abandoned. */
export function clearPendingUnsaved(): void {
  pendingAction = null;
}

/** Saves the configuration editor; the editor completes the pending action on success. */
export async function saveAndContinueUnsaved(): Promise<void> {
  unsavedDialogOpen.set(false);
  if (!unsavedGuard) {
    completePendingUnsaved();
    return;
  }
  await unsavedGuard.save();
}

/** Closes the terminal dock and leaves maximized mode. */
export function closeTerminalDock(): void {
  terminalMaximized.set(false);
  terminalDockOpen.set(false);
}

/** Toggles the terminal dock; closing also leaves maximized mode. */
export function toggleTerminalDock(): void {
  if (terminalDockOpen()) closeTerminalDock();
  else terminalDockOpen.set(true);
}

/** Resets navigation state for a fresh app instance. */
export function resetNavigation(): void {
  route.set({ page: "overview" });
  history.set([]);
  historyIndex.set(-1);
  sidebarCollapsed.set(false);
  sidebarWidth.set(SIDEBAR_DEFAULT_WIDTH);
  commandPaletteOpen.set(false);
  terminalDockOpen.set(false);
  terminalMaximized.set(false);
  terminalDockHeight.set(TERMINAL_DOCK_DEFAULT_HEIGHT);
  focusContainer.set(null);
  setUnsavedGuard(null);
}

/** Applies a route change and pushes it onto history. */
function applyNavigation(next: Route): void {
  const stack = history();
  const idx = historyIndex();
  const truncated = stack.slice(0, idx + 1);
  truncated.push(next);
  history.set(truncated);
  historyIndex.set(truncated.length - 1);
  route.set(next);
}

/** Navigates to a route, pushing onto history after resolving the unsaved-changes guard. */
export function navigate(next: Route): void {
  const current = route();
  if (routeKey(current) === routeKey(next)) {
    route.set(next);
    return;
  }
  if (!bypassGuardOnce && unsavedGuard?.isDirty()) {
    pendingAction = () => applyNavigation(next);
    unsavedDialogOpen.set(true);
    return;
  }
  applyNavigation(next);
}

/** Returns true when back navigation is available. */
export function canGoBack(): boolean {
  return historyIndex() > 0;
}

/** Navigates back in history; returns false when at the beginning. */
export function goBack(): boolean {
  const idx = historyIndex();
  if (idx <= 0) return false;
  const stack = history();
  const prev = stack[idx - 1];
  historyIndex.set(idx - 1);
  route.set(prev);
  return true;
}

/** Stable string key for a route (used for equality and testing). */
export function routeKey(r: Route): string {
  switch (r.page) {
    case "overview":
      return "overview";
    case "distros":
      return "distros";
    case "distro":
      return `distro:${r.name}`;
    case "wslc":
      return `wslc:${r.tab}`;
    case "tasks":
      return `tasks:${r.tab ?? "active"}`;
    case "settings":
      return `settings:${r.section ?? "general"}`;
  }
}

/** Human-readable title key for the title bar. */
export function routeTitleKey(r: Route): string {
  switch (r.page) {
    case "overview":
      return "shell.nav_overview";
    case "distros":
    case "distro":
      return "shell.nav_distros";
    case "wslc":
      return "shell.nav_wslc";
    case "tasks":
      return "shell.nav_tasks";
    case "settings":
      return "shell.nav_settings";
  }
}
