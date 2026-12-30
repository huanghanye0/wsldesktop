// Unified status badge mapping domain states to nsh-ui Badge variants.
import { Badge } from "nsh-ui";
import { t } from "nsh/i18n";

export type StatusTone = "success" | "secondary" | "warning" | "destructive" | "info";

const DOT_CLASS: Record<StatusTone, string> = {
  success: "bg-success",
  secondary: "bg-status-stopped",
  warning: "bg-warning",
  destructive: "bg-destructive",
  info: "bg-info",
};

const TEXT_CLASS: Record<StatusTone, string> = {
  success: "text-success",
  secondary: "text-muted-foreground",
  warning: "text-warning",
  destructive: "text-destructive",
  info: "text-info",
};

/** Props for {@link StatusBadge}. */
export interface StatusBadgeProps {
  label: string;
  tone: StatusTone;
  class?: string;
}

/** A status dot plus neutral text pill. */
export function StatusBadge(props: StatusBadgeProps) {
  return (
    <Badge
      variant="outline"
      presentation="dot"
      dotClass={DOT_CLASS[props.tone]}
      labelClass={TEXT_CLASS[props.tone]}
      class={props.class}
    >
      {props.label}
    </Badge>
  );
}

/** Maps a WSL distro state string to its display tone. */
export function distroStateTone(state: string): StatusTone {
  switch (state.toLowerCase()) {
    case "running":
      return "success";
    case "installing":
    case "converting":
    case "exporting":
    case "compacting":
      return "warning";
    case "uninstalling":
      return "destructive";
    default:
      return "secondary";
  }
}

/** Localizes a WSL distro state string. */
export function distroStateLabel(state: string): string {
  switch (state.toLowerCase()) {
    case "running":
      return t("common.running");
    case "stopped":
      return t("common.stopped");
    default:
      return state || t("common.unknown");
  }
}

/** Maps a task state string to its display tone. */
export function taskStateTone(state: string): StatusTone {
  switch (state) {
    case "running":
      return "info";
    case "queued":
    case "cancelling":
      return "warning";
    case "succeeded":
      return "success";
    case "failed":
      return "destructive";
    default:
      return "secondary";
  }
}

/** Localizes a task state string. */
export function taskStateLabel(state: string): string {
  switch (state) {
    case "queued":
      return t("tasks.state_queued");
    case "running":
      return t("tasks.state_running");
    case "cancelling":
      return t("tasks.state_cancelling");
    case "succeeded":
      return t("tasks.state_succeeded");
    case "failed":
      return t("tasks.state_failed");
    case "cancelled":
      return t("tasks.state_cancelled");
    default:
      return state;
  }
}

/** Maps a container state string to its display tone. */
export function containerStateTone(state: string | null | undefined): StatusTone {
  switch ((state ?? "").toLowerCase()) {
    case "running":
      return "success";
    case "paused":
    case "restarting":
    case "created":
      return "warning";
    case "dead":
    case "removing":
      return "destructive";
    default:
      return "secondary";
  }
}

/** Localizes a task kind string using `tasks.kind_*` keys. */
export function taskKindLabel(kind: string): string {
  const snake = kind
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/[-\s]+/g, "_")
    .toLowerCase();
  const key = `tasks.kind_${snake}`;
  const translated = t(key as "tasks.kind_wsl_start");
  return translated === key ? kind : translated;
}

