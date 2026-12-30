// Shared constants for the application.
export const APP_NAME = "WSLDesktop";
/** Height of the custom window title bar in points. */
export const TITLE_BAR_HEIGHT = 44;
export const GITHUB_REPO_URL = "https://github.com/huanghanye0/wsldesktop";
export const GITHUB_RELEASES_URL = "https://github.com/huanghanye0/wsldesktop/releases";
export const SIDEBAR_COLLAPSED_WIDTH = 64;
export const SIDEBAR_MIN_WIDTH = 180;
export const SIDEBAR_DEFAULT_WIDTH = 248;
export const SIDEBAR_MAX_WIDTH = 420;
export const TERMINAL_DOCK_MIN_HEIGHT = 180;
export const TERMINAL_DOCK_DEFAULT_HEIGHT = 280;
export const TERMINAL_DOCK_MAX_HEIGHT = 520;

/** Clamps a sidebar width to the expanded range, rounding to whole points. */
export function clampSidebarWidth(value: number): number {
  if (!Number.isFinite(value)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(value)));
}

/** Clamps a terminal dock height to its allowed range, rounding to whole points. */
export function clampTerminalDockHeight(value: number): number {
  if (!Number.isFinite(value)) return TERMINAL_DOCK_DEFAULT_HEIGHT;
  return Math.min(
    TERMINAL_DOCK_MAX_HEIGHT,
    Math.max(TERMINAL_DOCK_MIN_HEIGHT, Math.round(value)),
  );
}
export const LOW_DISK_THRESHOLD_BYTES = 5 * 1024 * 1024 * 1024;
export const REFRESH_INTERVAL_MS = 10_000;
export const TELEMETRY_INTERVAL_MS = 2_000;
