// Overview page: environment cards, host resources, storage, alerts, recent tasks, active containers.
import { effect, lifecycle, Scroll, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Alert, AlertAction, AlertDescription, AlertTitle, Button, Progress } from "nsh-ui";
import { AppIcon } from "../ui/AppIcon";
import { PageHeader, PageSection, StatCard } from "../ui/Layout";
import { StatusBadge, containerStateTone, taskKindLabel, taskStateLabel, taskStateTone } from "../ui/StatusBadge";
import {
  backend,
  hostStatus,
  patchSettings,
  refreshAll,
  settings,
  tasks,
  telemetry,
  windowFocused,
  wsl,
  wslc,
  wslcResources,
  setWslcResources,
} from "../store/appStore";
import { focusContainer, navigate } from "../app/navigation";
import { toastError } from "../ui/Toast";
import { openTerminalTab } from "./TerminalDock";
import { formatBytes, formatPercent, percentOf } from "../lib/format";
import {
  LOW_DISK_THRESHOLD_BYTES,
  REFRESH_INTERVAL_MS,
  TELEMETRY_INTERVAL_MS,
} from "../lib/constants";

/** Props for {@link OverviewPage}. */
export interface OverviewPageProps {
  onOpenInstall: () => void;
}

/** Overview dashboard. */
export function OverviewPage(props: OverviewPageProps) {

  // Sample telemetry only while visible and the window is focused.
  effect(() => {
    if (!windowFocused() || lifecycle() !== "active") return;
    let disposed = false;
    const sample = async () => {
      const distros = wsl()?.distros ?? [];
      const wslPaths: string[] = [];
      const drives = new Set<string>(["C:\\"]);
      const addDrive = (path: string) => {
        const m = /^([A-Za-z]):[\\/]/.exec(path.trim());
        if (m) drives.add(`${m[1].toUpperCase()}:\\`);
      };
      for (const d of distros) {
        const target = d.diskPath || d.basePath;
        if (target) {
          wslPaths.push(target);
          addDrive(target);
        }
      }
      const settingsFile = wslc()?.settingsFile ?? null;
      const wslcPaths: string[] = [];
      if (settingsFile) {
        addDrive(settingsFile);
        const idx = Math.max(settingsFile.lastIndexOf("\\"), settingsFile.lastIndexOf("/"));
        if (idx > 0) wslcPaths.push(settingsFile.slice(0, idx));
      }
      try {
        const snap = await backend.sampleTelemetry({
          drives: Array.from(drives),
          wslPaths,
          wslcPaths,
        });
        if (!disposed) telemetry.set(snap);
      } catch {
        // Telemetry is best-effort and never blocks the UI.
      }
    };
    void sample();
    const id = setInterval(() => void sample(), TELEMETRY_INTERVAL_MS);
    return () => {
      disposed = true;
      clearInterval(id);
    };
  });

  // Refresh active containers while overview is visible and focused.
  effect(() => {
    if (!windowFocused() || lifecycle() !== "active") return;
    const snap = wslc();
    if (!snap || snap.status !== "ready") return;
    const accessible = snap.sessions.filter((s) => s.isAccessible);
    const session = accessible.find((s) => s.isDefault) ?? accessible[0];
    if (!session) return;
    let disposed = false;
    const load = async () => {
      try {
        const list = await backend.listWslcResources(session.name);
        if (!disposed) setWslcResources(list);
      } catch {
        // Best effort; WSLC page owns primary error presentation.
      }
    };
    void load();
    const id = setInterval(() => void load(), REFRESH_INTERVAL_MS);
    return () => {
      disposed = true;
      clearInterval(id);
    };
  });

  const wslSnap = () => wsl();
  const wslcSnap = () => wslc();
  const tel = () => telemetry();
  const runningDistros = () => (wslSnap()?.distros ?? []).filter((d) => d.state.toLowerCase() === "running").length;
  const totalDistros = () => (wslSnap()?.distros ?? []).length;
  const accessibleSessions = () => (wslcSnap()?.sessions ?? []).filter((s) => s.isAccessible);
  const inaccessibleSessions = () => (wslcSnap()?.sessions ?? []).filter((s) => !s.isAccessible);
  const orphanedCount = () => (wslSnap()?.distros ?? []).filter((d) => d.isOrphaned).length;
  const lowDrives = () => (tel()?.drives ?? []).filter((d) => d.freeBytes < LOW_DISK_THRESHOLD_BYTES);
  const autostartDisabled = () => hostStatus()?.autostartStatus === "disabled";
  const unreadCrashes = () => {
    const ack = settings()?.acknowledgedCrashLogs ?? [];
    return (hostStatus()?.crashLogs ?? []).filter((c) => !ack.includes(c));
  };
  const telemetryWarnings = () => tel()?.warnings ?? [];
  const showPromo = () => {
    const s = settings();
    const env = wslcSnap();
    if (!s || s.dismissedWslcPromo) return false;
    if (!env || env.status === "notInstalled") return false;
    return true;
  };
  const hasAlerts = () =>
    orphanedCount() > 0 ||
    lowDrives().length > 0 ||
    autostartDisabled() ||
    unreadCrashes().length > 0 ||
    telemetryWarnings().length > 0 ||
    inaccessibleSessions().length > 0 ||
    showPromo();

  const recentTasks = () => [...tasks()].sort((a, b) => b.createdAt - a.createdAt).slice(0, 5);
  const runningContainers = () =>
    wslcResources()
      .filter((r) => r.kind === "container" && (r.state ?? "").toLowerCase() === "running")
      .slice(0, 6);

  const dismissPromo = async () => {
    try {
      await patchSettings({ dismissedWslcPromo: true });
    } catch {
      // Dismissal is non-critical.
    }
  };

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-6 p-6">
      <PageHeader
        title={t("overview.title")}
        description={t("overview.description")}
        actions={
          <View class="flex-row items-center gap-2">
            <Button variant="outline" size="sm" onPress={() => navigate({ page: "distros" })}>
              <View class="flex-row items-center gap-1.5">
                <AppIcon name="boxes" size={14} />
                <Text>{t("overview.view_all_distros")}</Text>
              </View>
            </Button>
            <Button variant="default" size="sm" onPress={() => props.onOpenInstall()}>
              <View class="flex-row items-center gap-1.5">
                <AppIcon name="plus" size={14} />
                <Text>{t("overview.quick_install")}</Text>
              </View>
            </Button>
          </View>
        }
      />

      <View class="flex-row gap-4 flex-wrap">
        {/* WSL card */}
        <View class="flex-1 min-w-[280px] rounded-xl border border-border bg-card p-4 gap-3">
          <View class="flex-row items-center justify-between">
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-lg bg-accent-soft">
                <AppIcon name="boxes" size={16} class="text-primary" />
              </View>
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">{t("overview.wsl_card_title")}</Text>
                <Text class="text-xs text-muted-foreground">
                  {wslSnap()?.wslVersion ? `WSL ${wslSnap()?.wslVersion}` : t("common.unknown")}
                </Text>
              </View>
            </View>
            <StatusBadge
              label={wslSnap()?.status === "ready" ? t("common.ready") : t("common.warning")}
              tone={wslSnap()?.status === "ready" ? "success" : "warning"}
            />
          </View>
          <Text class="text-2xl font-semibold text-foreground tabular-nums">
            {t("overview.wsl_running_summary", { running: runningDistros(), total: totalDistros() })}
          </Text>
          <If when={wslSnap()?.kernelVersion}>
            <Text class="text-xs text-muted-foreground">
              {t("overview.wsl_kernel", { version: wslSnap()?.kernelVersion ?? "" })}
            </Text>
          </If>
          <Button variant="ghost" size="xs" class="self-start" onPress={() => navigate({ page: "distros" })}>
            <Text>{t("overview.view_all_distros")}</Text>
          </Button>
        </View>

        {/* WSLC card */}
        <View class="flex-1 min-w-[280px] rounded-xl border border-border bg-card p-4 gap-3">
          <View class="flex-row items-center justify-between">
            <View class="flex-row items-center gap-2">
              <View class="size-8 items-center justify-center rounded-lg bg-accent-soft">
                <AppIcon name="container" size={16} class="text-primary" />
              </View>
              <View class="gap-0.5">
                <Text class="text-sm font-semibold text-foreground">{t("overview.wslc_card_title")}</Text>
                <Text class="text-xs text-muted-foreground">
                  {wslcSnap()?.clientVersion ? `WSLC ${wslcSnap()?.clientVersion}` : t("common.unknown")}
                </Text>
              </View>
            </View>
            <StatusBadge
              label={
                wslcSnap()?.status === "ready"
                  ? t("common.ready")
                  : wslcSnap()?.status === "standby"
                    ? t("common.standby")
                    : t("common.warning")
              }
              tone={wslcSnap()?.status === "ready" ? "success" : wslcSnap()?.status === "standby" ? "secondary" : "warning"}
            />
          </View>
          <If
            when={(wslcSnap()?.sessions ?? []).length > 0}
            else={
              <Text class="text-sm text-muted-foreground">{t("overview.wslc_not_started")}</Text>
            }
          >
            <Text class="text-2xl font-semibold text-foreground tabular-nums">
              {t("overview.wslc_sessions_summary", { count: accessibleSessions().length })}
            </Text>
          </If>
          <Button variant="ghost" size="xs" class="self-start" onPress={() => navigate({ page: "wslc", tab: "containers" })}>
            <Text>{t("overview.view_all_containers")}</Text>
          </Button>
        </View>

        {/* Host resources card */}
        <View class="flex-1 min-w-[300px] rounded-xl border border-border bg-card p-4 gap-3">
          <View class="flex-row items-center gap-2">
            <View class="size-8 items-center justify-center rounded-lg bg-accent-soft">
              <AppIcon name="cpu" size={16} class="text-primary" />
            </View>
            <Text class="text-sm font-semibold text-foreground">{t("overview.host_card_title")}</Text>
          </View>
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs text-muted-foreground">{t("overview.cpu_label")}</Text>
              <Text class="text-xs font-medium text-foreground tabular-nums">{formatPercent(tel()?.hostCpuPercent)}</Text>
            </View>
            <Progress
              value={tel()?.hostCpuPercent ?? 0}
              trackClass="h-1.5 bg-muted"
              indicatorClass="bg-primary"
            />
          </View>
          <View class="gap-1.5">
            <View class="flex-row items-center justify-between">
              <Text class="text-xs text-muted-foreground">{t("overview.memory_label")}</Text>
              <Text class="text-xs font-medium text-foreground tabular-nums">
                {formatBytes(tel()?.memoryUsedBytes ?? 0)} / {formatBytes(tel()?.memoryTotalBytes ?? 0)}
              </Text>
            </View>
            <Progress
              value={percentOf(tel()?.memoryUsedBytes ?? 0, tel()?.memoryTotalBytes ?? 1)}
              trackClass="h-1.5 bg-muted"
              indicatorClass="bg-info"
            />
          </View>
          <View class="gap-1">
            <Text class="text-xs text-muted-foreground">
              {t("overview.wsl_overhead", {
                cpu: formatPercent(tel()?.wslCpuPercent),
                mem: formatBytes(tel()?.wslMemoryBytes ?? 0),
              })}
            </Text>
            <Text class="text-xs text-muted-foreground">
              {t("overview.wslc_overhead", {
                cpu: formatPercent(tel()?.wslcCpuPercent),
                mem: formatBytes(tel()?.wslcMemoryBytes ?? 0),
              })}
            </Text>
          </View>
        </View>
      </View>

      <PageSection title={t("overview.storage_title")}>
        <View class="flex-row gap-4 flex-wrap">
          <StatCard
            title={t("overview.storage_wsl")}
            value={formatBytes(tel()?.wslStorageBytes ?? 0)}
            icon="hardDrive"
            class="flex-1 min-w-[200px]"
          />
          <StatCard
            title={t("overview.storage_wslc")}
            value={formatBytes(tel()?.wslcStorageBytes ?? 0)}
            icon="database"
            class="flex-1 min-w-[200px]"
          />
          <Each of={tel()?.drives ?? []} key={(d) => d.drive}>
            {(drive) => (
              <StatCard
                title={drive().drive}
                value={formatBytes(drive().freeBytes)}
                subtitle={t("overview.storage_drive_free", {
                  free: formatBytes(drive().freeBytes),
                  total: formatBytes(drive().totalBytes),
                })}
                progress={percentOf(drive().totalBytes - drive().freeBytes, drive().totalBytes)}
                progressTone={drive().freeBytes < LOW_DISK_THRESHOLD_BYTES ? "destructive" : "primary"}
                class="flex-1 min-w-[200px]"
              />
            )}
          </Each>
        </View>
        <If when={(wslSnap()?.distros ?? []).some((d) => !!d.diskPath)}>
          <View class="mt-3 gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">{t("overview.storage_distros")}</Text>
            <Each of={(wslSnap()?.distros ?? []).filter((d) => !!d.diskPath)} key={(d) => d.name}>
              {(distro) => (
                <View class="flex-row items-center gap-3 rounded-lg border border-border-subtle bg-card px-3 py-2">
                  <Text class="text-sm text-foreground flex-1 truncate">{distro().name}</Text>
                  <Text class="text-xs text-muted-foreground tabular-nums">
                    {formatBytes(distro().logicalBytes ?? 0)} / {formatBytes(distro().capacityBytes ?? 0)}
                  </Text>
                  <Text class="text-xs text-foreground tabular-nums w-24 text-right">
                    {formatBytes(distro().allocatedBytes ?? 0)}
                  </Text>
                </View>
              )}
            </Each>
          </View>
        </If>
      </PageSection>

      <If when={hasAlerts()}>
        <PageSection title={t("overview.alerts_title")}>
          <View class="gap-2">
            <If when={orphanedCount() > 0}>
              <Alert variant="warning" icon="triangle-alert">
                <AlertTitle>
                  <Text class="text-sm font-medium">{t("overview.alert_orphaned", { count: orphanedCount() })}</Text>
                </AlertTitle>
                <AlertAction>
                  <Button variant="ghost" size="xs" onPress={() => navigate({ page: "distros" })}>
                    <Text>{t("overview.view_all_distros")}</Text>
                  </Button>
                </AlertAction>
              </Alert>
            </If>
            <Each of={lowDrives()} key={(d) => d.drive}>
              {(drive) => (
                <Alert variant="destructive" icon="triangle-alert">
                  <AlertTitle>
                    <Text class="text-sm font-medium">
                      {t("overview.alert_low_disk", {
                        drive: drive().drive,
                        free: formatBytes(drive().freeBytes),
                      })}
                    </Text>
                  </AlertTitle>
                </Alert>
              )}
            </Each>
            <If when={autostartDisabled()}>
              <Alert variant="warning" icon="triangle-alert">
                <AlertTitle>
                  <Text class="text-sm font-medium">{t("overview.alert_autostart_disabled")}</Text>
                </AlertTitle>
                <AlertAction>
                  <Button variant="ghost" size="xs" onPress={() => navigate({ page: "settings", section: "desktop" })}>
                    <Text>{t("shell.nav_settings")}</Text>
                  </Button>
                </AlertAction>
              </Alert>
            </If>
            <If when={unreadCrashes().length > 0}>
              <Alert variant="warning" icon="triangle-alert">
                <AlertTitle>
                  <Text class="text-sm font-medium">
                    {t("overview.alert_crash_logs", { count: unreadCrashes().length })}
                  </Text>
                </AlertTitle>
                <AlertAction>
                  <Button variant="ghost" size="xs" onPress={() => navigate({ page: "settings", section: "diagnostics" })}>
                    <Text>{t("common.details")}</Text>
                  </Button>
                </AlertAction>
              </Alert>
            </If>
            <If when={telemetryWarnings().length > 0}>
              <Alert variant="warning" icon="triangle-alert">
                <AlertTitle>
                  <Text class="text-sm font-medium">{t("overview.alert_telemetry_partial")}</Text>
                </AlertTitle>
                <AlertDescription>
                  <Text class="text-xs text-muted-foreground">{telemetryWarnings().join("; ")}</Text>
                </AlertDescription>
              </Alert>
            </If>
            <If when={inaccessibleSessions().length > 0}>
              <Alert variant="info" icon="info">
                <AlertTitle>
                  <Text class="text-sm font-medium">
                    {t("overview.alert_wslc_inaccessible", { count: inaccessibleSessions().length })}
                  </Text>
                </AlertTitle>
              </Alert>
            </If>
            <If when={showPromo()}>
              <Alert variant="info" icon="info">
                <AlertTitle>
                  <Text class="text-sm font-medium">{t("overview.alert_wslc_promo_title")}</Text>
                </AlertTitle>
                <AlertDescription>
                  <Text class="text-xs text-muted-foreground">{t("overview.alert_wslc_promo_desc")}</Text>
                </AlertDescription>
                <AlertAction>
                  <Button variant="ghost" size="xs" onPress={() => void dismissPromo()}>
                    <Text>{t("overview.alert_dismiss")}</Text>
                  </Button>
                </AlertAction>
              </Alert>
            </If>
          </View>
        </PageSection>
      </If>

      <View class="flex-row gap-6 flex-wrap">
        <PageSection
          title={t("overview.recent_tasks_title")}
          class="flex-1 min-w-[360px]"
          action={
            <Button variant="ghost" size="xs" onPress={() => navigate({ page: "tasks" })}>
              <Text>{t("overview.view_all_tasks")}</Text>
            </Button>
          }
        >
          <If
            when={recentTasks().length > 0}
            else={<Text class="text-xs text-muted-foreground">{t("overview.recent_tasks_empty")}</Text>}
          >
            <View class="gap-1.5">
              <Each of={recentTasks()} key={(task) => task.id}>
                {(task) => (
                  <View
                    class="hover:bg-accent flex-row items-center gap-3 rounded-lg border border-border-subtle bg-card px-3 py-2"
                    role="button"
                    accessibilityLabel={`${taskKindLabel(task().kind)} ${task().target}`}
                    onPress={() => navigate({ page: "tasks" })}
                  >
                    <View class="flex-1 min-w-0 gap-1">
                      <View class="flex-row items-center gap-2">
                        <Text class="text-sm text-foreground truncate">{taskKindLabel(task().kind)}</Text>
                        <Text class="text-xs text-muted-foreground truncate">{task().target}</Text>
                      </View>
                      <If when={task().state === "running"}>
                        <Progress
                          value={taskProgressPercent(task().progress)}
                          indeterminate={task().progress.kind === "indeterminate"}
                          trackClass="h-1 bg-muted"
                          indicatorClass="bg-primary"
                        />
                      </If>
                    </View>
                    <StatusBadge
                      label={taskStateLabel(task().state)}
                      tone={taskStateTone(task().state)}
                    />
                  </View>
                )}
              </Each>
            </View>
          </If>
        </PageSection>

        <PageSection
          title={t("overview.active_containers_title")}
          class="flex-1 min-w-[360px]"
          action={
            <Button variant="ghost" size="xs" onPress={() => navigate({ page: "wslc", tab: "containers" })}>
              <Text>{t("overview.view_all_containers")}</Text>
            </Button>
          }
        >
          <If
            when={runningContainers().length > 0}
            else={<Text class="text-xs text-muted-foreground">{t("overview.active_containers_empty")}</Text>}
          >
            <View class="gap-1.5">
              <Each of={runningContainers()} key={(r) => `${r.session}-${r.id}`}>
                {(res) => (
                  <View
                    class="hover:bg-accent flex-row items-center gap-3 rounded-lg border border-border-subtle bg-card px-3 py-2"
                    role="button"
                    accessibilityLabel={res().name || res().id}
                    onPress={() => {
                      focusContainer.set({ session: res().session, id: res().id });
                      navigate({ page: "wslc", tab: "containers" });
                    }}
                  >
                    <AppIcon name="container" size={14} class="text-muted-foreground" />
                    <Text class="text-sm text-foreground flex-1 truncate">{res().name || res().id}</Text>
                    <StatusBadge
                      label={res().state ?? t("common.running")}
                      tone={containerStateTone(res().state)}
                    />
                  </View>
                )}
              </Each>
            </View>
          </If>
        </PageSection>
      </View>

      <PageSection title={t("overview.quick_actions")}>
        <View class="flex-row items-center gap-2 flex-wrap">
          <Button variant="outline" size="sm" onPress={() => props.onOpenInstall()}>
            <View class="flex-row items-center gap-1.5">
              <AppIcon name="download" size={14} />
              <Text>{t("overview.quick_install")}</Text>
            </View>
          </Button>
          <Button
            variant="outline"
            size="sm"
            onPress={() => {
              openTerminalTab({ kind: "defaultWsl" });
            }}
          >
            <View class="flex-row items-center gap-1.5">
              <AppIcon name="squareTerminal" size={14} />
              <Text>{t("overview.quick_terminal")}</Text>
            </View>
          </Button>
          <Button
            variant="outline"
            size="sm"
            onPress={() => {
              void refreshAll().catch((err) => toastError(t("common.error"), err));
            }}
          >
            <View class="flex-row items-center gap-1.5">
              <AppIcon name="refresh" size={14} />
              <Text>{t("overview.quick_refresh")}</Text>
            </View>
          </Button>
        </View>
      </PageSection>
    </Scroll>
  );
}

/** Computes a progress percentage from a TaskProgress snapshot. */
export function taskProgressPercent(p: {
  kind: string;
  completed?: number | null;
  total?: number | null;
  transferredBytes?: number | null;
  totalBytes?: number | null;
}): number {
  if (p.total && p.total > 0 && p.completed !== null && p.completed !== undefined) {
    return percentOf(p.completed, p.total);
  }
  if (p.totalBytes && p.totalBytes > 0 && p.transferredBytes !== null && p.transferredBytes !== undefined) {
    return percentOf(p.transferredBytes, p.totalBytes);
  }
  return 0;
}
