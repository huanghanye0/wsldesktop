// Bottom status bar: engine status, versions, terminal launcher, active tasks, data directory mode.
import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Button } from "nsh-ui";
import { AppIcon } from "../ui/AppIcon";
import { activeTasks, hostStatus, wsl, wslc } from "../store/appStore";
import { navigate, terminalDockOpen, terminalMaximized, toggleTerminalDock } from "./navigation";
import { openTerminalTab, terminalTabCount } from "../pages/TerminalDock";

/** Bottom status bar (28px). */
export function StatusBar() {
  const wslVersion = () => wsl()?.wslVersion ?? null;
  const wslcVersion = () => wslc()?.clientVersion ?? null;
  const wslcStatus = () => wslc()?.status ?? "standby";
  const activeCount = () => activeTasks().length;
  const activeList = () => activeTasks();
  const firstTaskLabel = () => {
    const list = activeList();
    if (list.length === 0) return "";
    const first = list[0];
    return list.length === 1
      ? `${first.kind} · ${first.target}`
      : `${first.kind} · ${first.target} +${list.length - 1}`;
  };
  const openTasks = () => navigate({ page: "tasks" });
  const openTerminal = () => {
    if (terminalDockOpen()) {
      toggleTerminalDock();
      return;
    }
    if (terminalTabCount() === 0) {
      // Creates a default tab and opens the dock.
      openTerminalTab({ kind: "defaultWsl" });
    } else {
      terminalDockOpen.set(true);
    }
  };
  const runMode = () => hostStatus()?.runMode ?? "standard";
  const modeLabel = () => {
    const mode = runMode();
    return mode === "portable"
      ? t("shell.status_portable")
      : mode === "custom"
        ? t("shell.status_custom_dir")
        : t("shell.status_standard");
  };
  const wslcDot = () => {
    const st = wslcStatus();
    if (st === "ready") return "bg-success";
    if (st === "standby") return "bg-status-stopped";
    return "bg-warning";
  };
  const wslDot = () => {
    const st = wsl()?.status ?? "ready";
    return st === "ready" ? "bg-success" : "bg-warning";
  };
  return (
    <View class="flex-row items-center justify-between gap-3 border-t border-border bg-surface-sunken px-3 h-7 shrink-0">
      <View class="flex-row items-center gap-3 min-w-0">
        <View class="flex-row items-center gap-1.5">
          <View class={`size-1.5 rounded-full ${wslDot()}`} />
          <Text class="text-[11px] text-muted-foreground">
            {wslVersion() ? t("shell.status_wsl", { version: wslVersion() ?? "" }) : "WSL"}
          </Text>
        </View>
        <View class="flex-row items-center gap-1.5">
          <View class={`size-1.5 rounded-full ${wslcDot()}`} />
          <Text class="text-[11px] text-muted-foreground">
            {wslcVersion() ? t("shell.status_wslc", { version: wslcVersion() ?? "" }) : "WSLC"}
          </Text>
        </View>
      </View>
      <View class="flex-row items-center gap-3 shrink-0">
        <If when={activeCount() > 0}>
          <View
            class="hover:bg-accent flex-row items-center gap-1.5 rounded px-1.5 h-5"
            role="button"
            accessibilityLabel={t("shell.status_tasks_button", { count: activeCount() })}
            onPress={openTasks}
          >
            <AppIcon name="loader" size={12} class="text-info animate-spin" />
            <Text class="text-[11px] text-info">
              {t("shell.status_tasks_progress", { count: activeCount(), task: firstTaskLabel() })}
            </Text>
          </View>
        </If>
        <Button
          variant="ghost"
          size="xs"
          testID="statusbar-terminal"
          accessibilityLabel={t("shell.toggle_terminal")}
          onPress={openTerminal}
        >
          <View class="flex-row items-center gap-1">
            <AppIcon
              name="squareTerminal"
              size={12}
              class={terminalDockOpen() || terminalMaximized() ? "text-primary" : "text-muted-foreground"}
            />
            <Text class="text-[11px] text-muted-foreground">{t("shell.terminal_title")}</Text>
          </View>
        </Button>
        <View class="flex-row items-center gap-1">
          <AppIcon name="database" size={12} class="text-muted-foreground" />
          <Text class="text-[11px] text-muted-foreground">{modeLabel()}</Text>
        </View>
      </View>
    </View>
  );
}
