// Presentation formatting helpers built on Intl and the Rust Format module.
import { Format } from "wsldesktop-native";

/** Formats bytes with binary IEC units. */
export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return "—";
  return Format.formatBytes(Math.max(0, Math.round(bytes)));
}

/** Formats milliseconds as a concise human duration. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  return Format.formatDuration(Math.max(0, Math.round(ms)));
}

const timeFmt = new Intl.DateTimeFormat(undefined, {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

/** Formats a Unix millisecond timestamp using the active locale. */
export function formatTime(unixMs: number | null | undefined): string {
  if (unixMs === null || unixMs === undefined || unixMs <= 0) return "—";
  return timeFmt.format(new Date(unixMs));
}

/** Formats a percentage value (0..100) with one decimal place. */
export function formatPercent(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return `${value.toFixed(1)}%`;
}

/** Computes an integer percentage, clamped to 0..100. */
export function percentOf(used: number, total: number): number {
  if (!Number.isFinite(used) || !Number.isFinite(total) || total <= 0) return 0;
  return Math.max(0, Math.min(100, (used / total) * 100));
}

