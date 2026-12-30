// WSLC page: environment states, sessions, resource tabs, container inspector.
import { computed, effect, linkedSignal, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import {
  Alert,
  AlertAction,
  AlertTitle,
  Button,
  Input,
  DataTable,
  DropdownMenu,
  DropdownMenuItem,
  DropdownMenuSeparator,
  Select,
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "nsh-ui";
import type { RegistryCredential, WslcResource, WslcStats } from "wsldesktop-native";
import type { DataTableColumn, DataTablePress } from "nsh-ui";
import { AppIcon } from "../ui/AppIcon";
import { EmptyState, LoadingState, PageHeader } from "../ui/Layout";
import { Toolbar } from "../ui/Toolbar";
import { CodeBlock } from "../ui/Detail";
import { StatusBadge, containerStateTone } from "../ui/StatusBadge";
import {
  backend,
  setWslcResources,
  tasks,
  windowFocused,
  wslc,
  wslcResources,
} from "../store/appStore";
import { focusContainer, navigate, type WslcTab } from "../app/navigation";
import { REFRESH_INTERVAL_MS, TITLE_BAR_HEIGHT } from "../lib/constants";
import { openTerminalTab } from "./TerminalDock";
import { formatBytes } from "../lib/format";
import { formatError } from "../lib/errors";
import { toastError, toastInfo } from "../ui/Toast";
import { RunContainerDialog } from "./RunContainerDialog";
import {
  CreateNetworkDialog,
  CreateVolumeDialog,
  LoadImageDialog,
  PruneDialog,
  PullImageDialog,
  PushImageDialog,
  RegistryLoginDialog,
  RemoveResourceDialog,
  SaveImageDialog,
} from "./ResourceDialogs";

/** Props for {@link WslcPage}. */
export interface WslcPageProps {
  tab: WslcTab;
}

/** WSLC container management page. */
export function WslcPage(props: WslcPageProps) {
  const tab = () => props.tab;
  const session = signal("");
  const loading = signal(false);
  const loadError = signal<string | null>(null);
  const query = signal("");
  const dialog = signal<string | null>(null);
  const removeTarget = signal<WslcResource | null>(null);
  const inspector = signal<WslcResource | null>(null);
  const credentials = signal<RegistryCredential[]>([]);
  const credentialsLoading = signal(false);
  const credentialsError = signal<string | null>(null);

  const loadCredentials = async () => {
    credentialsLoading.set(true);
    credentialsError.set(null);
    try {
      credentials.set(await backend.registryCredentials());
    } catch (err) {
      credentialsError.set(formatError(err));
    } finally {
      credentialsLoading.set(false);
    }
  };

  // Load stored credentials when the Registries tab is shown and whenever a login/logout task settles.
  effect(() => {
    if (tab() !== "registries") return;
    const registryTaskState = tasks()
      .filter((t) => t.kind === "wslc_registry_login" || t.kind === "wslc_registry_logout")
      .map((t) => `${t.id}:${t.state}`)
      .join(",");
    void registryTaskState;
    untracked(() => void loadCredentials());
  });

  const snap = () => wslc();
  const status = () => snap()?.status ?? "standby";
  const sessions = () => snap()?.sessions ?? [];
  const accessibleSessions = () => sessions().filter((s) => s.isAccessible);
  const effectiveSession = () => {
    const cur = session();
    if (cur && accessibleSessions().some((s) => s.name === cur)) return cur;
    const def = accessibleSessions().find((s) => s.isDefault) ?? accessibleSessions()[0];
    return def?.name ?? "";
  };

  // Load resources when session/status/window focus changes.
  effect(() => {
    if (!windowFocused() || status() !== "ready") return;
    const sess = effectiveSession();
    if (!sess) return;
    let disposed = false;
    const load = async () => {
      if (!disposed) untracked(() => {
        loading.set(true);
        loadError.set(null);
      });
      try {
        const list = await backend.listWslcResources(sess);
        if (!disposed) setWslcResources(list);
      } catch (err) {
        if (!disposed) loadError.set(formatError(err));
      } finally {
        if (!disposed) loading.set(false);
      }
    };
    void load();
    const id = setInterval(() => void load(), REFRESH_INTERVAL_MS);
    return () => {
      disposed = true;
      clearInterval(id);
    };
  });

  // Subscribe to session events only while ready and focused; refresh resources on events.
  const eventsEpoch = signal(0);
  effect(() => {
    eventsEpoch();
    if (!windowFocused() || status() !== "ready") return;
    const sess = effectiveSession();
    if (!sess) return;
    let disposed = false;
    let pending = false;
    let retryTimer: number | undefined;
    const scheduleRetry = () => {
      if (disposed || retryTimer !== undefined) return;
      retryTimer = setTimeout(() => {
        retryTimer = undefined;
        if (!disposed) untracked(() => eventsEpoch.update((n) => n + 1));
      }, 5000);
    };
    const stop = backend.subscribeEvents(sess, (msg) => {
      if (disposed) return;
      if (msg.kind === "lines" && !pending) {
        pending = true;
        void backend
          .listWslcResources(sess)
          .then((list) => {
            if (!disposed) setWslcResources(list);
          })
          .catch(() => { })
          .finally(() => {
            pending = false;
          });
      } else if (msg.kind === "error") {
        loadError.set(msg.data ?? formatError("WSLC event stream failed"));
        scheduleRetry();
      } else if (msg.kind === "exit") {
        if (msg.code !== null && msg.code !== undefined && msg.code !== 0) {
          loadError.set(formatError(`WSLC event stream exited with code ${msg.code}`));
          scheduleRetry();
        }
      }
    });
    return () => {
      disposed = true;
      clearTimeout(retryTimer);
      retryTimer = undefined;
      try {
        stop();
      } catch {
        // Stop is idempotent.
      }
    };
  });

  // Open the requested container inspector after a navigation/tray/overview jump.
  effect(() => {
    const target = focusContainer();
    if (!target || status() !== "ready") return;
    if (!accessibleSessions().some((s) => s.name === target.session)) return;
    if (effectiveSession() !== target.session) {
      untracked(() => session.set(target.session));
      return;
    }
    const row = wslcResources().find(
      (r) => r.kind === "container" && r.id === target.id,
    );
    if (row) {
      untracked(() => {
        inspector.set(row);
        focusContainer.set(null);
      });
    }
  });

  const refresh = async () => {
    try {
      await backend.refreshWslc();
      const sess = effectiveSession();
      if (sess && status() === "ready") {
        setWslcResources(await backend.listWslcResources(sess));
      }
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const submit = (request: Parameters<typeof backend.wslcAction>[0]) => {
    try {
      backend.wslcAction(request);
      toastInfo(t("wsl.action_submitted"));
      return true;
    } catch (err) {
      toastError(t("common.error"), err);
      return false;
    }
  };

  const startDefaultSession = () => {
    submit({ kind: "sessionStart", session: "default" });
  };

  const stopSession = () => {
    const sess = effectiveSession();
    if (sess) submit({ kind: "sessionStop", session: sess });
  };

  const openShell = (target: { kind: string; containerId?: string; session?: string }) => {
    openTerminalTab({
      kind: target.kind,
      session: target.session ?? effectiveSession(),
      containerId: target.containerId ?? null,
    });
  };

  const filteredByKind = computed<Record<string, WslcResource[]>>(() => {
    const q = query().trim().toLowerCase();
    const out: Record<string, WslcResource[]> = {
      container: [],
      image: [],
      volume: [],
      network: [],
    };
    for (const r of wslcResources()) {
      if (
        q &&
        !r.name.toLowerCase().includes(q) &&
        !r.id.toLowerCase().includes(q) &&
        !(r.image ?? "").toLowerCase().includes(q)
      ) {
        continue;
      }
      (out[r.kind] ??= []).push(r);
    }
    return out;
  });

  const filtered = (kind: string) => filteredByKind()[kind] ?? [];

  const containerColumns = (): DataTableColumn[] => [
    {
      key: "name",
      title: t("common.name"),
      width: 220,
      grow: 2,
      renderCell: (cell) => {
        const row = filtered("container")[cell.row];
        if (!row) return null;
        return (
          <View class="gap-0.5">
            <Text class="text-sm font-medium text-foreground truncate">{row.name || row.id}</Text>
            <Text class="text-[11px] font-mono text-muted-foreground truncate">{row.id.slice(0, 12)}</Text>
          </View>
        );
      },
    },
    {
      key: "state",
      title: t("common.status"),
      width: 110,
      renderCell: (cell) => {
        const row = filtered("container")[cell.row];
        if (!row) return null;
        return <StatusBadge label={row.state ?? t("common.unknown")} tone={containerStateTone(row.state)} />;
      },
    },
    { key: "image", title: t("wslc.col_image"), width: 200, grow: 1 },
    { key: "ports", title: t("wslc.col_ports"), width: 140 },
    {
      key: "actions",
      title: t("common.actions"),
      width: 56,
      selectable: false,
      renderCell: (cell) => {
        const row = filtered("container")[cell.row];
        if (!row) return null;
        const running = (row.state ?? "").toLowerCase() === "running";
        return (
          <DropdownMenu
            size="sm"
            trigger={
              <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.actions")}>
                <AppIcon name="ellipsis" size={14} />
              </Button>
            }
          >
            <DropdownMenuItem disabled={running} onSelect={() => submit({ kind: "start", session: effectiveSession(), id: row.id })}>
              <Text>{t("common.start")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem disabled={!running} onSelect={() => submit({ kind: "stop", session: effectiveSession(), id: row.id })}>
              <Text>{t("common.stop")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => submit({ kind: "restart", session: effectiveSession(), id: row.id })}>
              <Text>{t("common.restart")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openShell({ kind: "wslcContainer", session: effectiveSession(), containerId: row.id })}>
              <Text>{t("wslc.action_shell")}</Text>
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem variant="destructive" onSelect={() => removeTarget.set(row)}>
              <Text>{t("common.remove")}</Text>
            </DropdownMenuItem>
          </DropdownMenu>
        );
      },
    },
  ];

  const imageColumns = (): DataTableColumn[] => [
    { key: "name", title: t("common.name"), width: 260, grow: 2 },
    { key: "id", title: "ID", width: 140 },
    {
      key: "sizeBytes",
      title: t("common.size"),
      width: 100,
      renderCell: (cell) => {
        const row = filtered("image")[cell.row];
        return <Text class="text-xs tabular-nums">{formatBytes(row?.sizeBytes ?? 0)}</Text>;
      },
    },
    {
      key: "actions",
      title: t("common.actions"),
      width: 56,
      selectable: false,
      renderCell: (cell) => {
        const row = filtered("image")[cell.row];
        if (!row) return null;
        return (
          <DropdownMenu
            size="sm"
            trigger={
              <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.actions")}>
                <AppIcon name="ellipsis" size={14} />
              </Button>
            }
          >
            <DropdownMenuItem onSelect={() => inspector.set(row)}>
              <Text>{t("wslc.action_inspect")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => dialog.set(`push:${row.name}`)}>
              <Text>{t("wslc.action_push")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem variant="destructive" onSelect={() => removeTarget.set(row)}>
              <Text>{t("common.remove")}</Text>
            </DropdownMenuItem>
          </DropdownMenu>
        );
      },
    },
  ];

  const volumeColumns = (): DataTableColumn[] => [
    { key: "name", title: t("common.name"), width: 220, grow: 2 },
    { key: "driver", title: t("wslc.col_driver"), width: 120 },
    {
      key: "actions",
      title: t("common.actions"),
      width: 56,
      selectable: false,
      renderCell: (cell) => {
        const row = filtered("volume")[cell.row];
        if (!row) return null;
        return (
          <DropdownMenu
            size="sm"
            trigger={
              <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.actions")}>
                <AppIcon name="ellipsis" size={14} />
              </Button>
            }
          >
            <DropdownMenuItem onSelect={() => inspector.set(row)}>
              <Text>{t("wslc.action_inspect")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem variant="destructive" onSelect={() => removeTarget.set(row)}>
              <Text>{t("common.remove")}</Text>
            </DropdownMenuItem>
          </DropdownMenu>
        );
      },
    },
  ];

  const networkColumns = (): DataTableColumn[] => [
    { key: "name", title: t("common.name"), width: 220, grow: 2 },
    { key: "driver", title: t("wslc.col_driver"), width: 120 },
    { key: "subnet", title: t("wslc.col_subnet"), width: 180 },
    {
      key: "actions",
      title: t("common.actions"),
      width: 56,
      selectable: false,
      renderCell: (cell) => {
        const row = filtered("network")[cell.row];
        if (!row) return null;
        return (
          <DropdownMenu
            size="sm"
            trigger={
              <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.actions")}>
                <AppIcon name="ellipsis" size={14} />
              </Button>
            }
          >
            <DropdownMenuItem onSelect={() => inspector.set(row)}>
              <Text>{t("wslc.action_inspect")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem variant="destructive" onSelect={() => removeTarget.set(row)}>
              <Text>{t("common.remove")}</Text>
            </DropdownMenuItem>
          </DropdownMenu>
        );
      },
    },
  ];

  const onRowPress = (kind: string) => (e: DataTablePress) => {
    const rows = filtered(kind);
    const row = rows[e.row];
    if (!row) return;
    const cols = kind === "container" ? containerColumns() : kind === "image" ? imageColumns() : kind === "volume" ? volumeColumns() : networkColumns();
    if (e.column !== undefined && e.column !== null && cols[e.column]?.key === "actions") return;
    inspector.set(row);
  };

  return (
    <View class="flex-1 min-h-0">
      <View class="p-6 pb-3 gap-4">
        <PageHeader
          title={t("wslc.title")}
          description={t("wslc.description")}
          actions={
            <View class="flex-row items-center gap-2">
              <Button variant="outline" size="sm" onPress={() => void refresh()}>
                <View class="flex-row items-center gap-1.5">
                  <AppIcon name="refresh" size={14} />
                  <Text>{t("common.refresh")}</Text>
                </View>
              </Button>
              <If when={status() === "standby"}>
                <Button variant="default" size="sm" onPress={startDefaultSession}>
                  <Text>{t("wslc.session_start_default")}</Text>
                </Button>
              </If>
              <If when={status() === "ready" && effectiveSession()}>
                <Button variant="outline" size="sm" onPress={stopSession}>
                  <Text>{t("wslc.session_stop")}</Text>
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  onPress={() => openShell({ kind: "wslcSession", session: effectiveSession() })}
                >
                  <Text>{t("wslc.session_shell")}</Text>
                </Button>
              </If>
            </View>
          }
        />
      </View>

      <If when={status() === "notInstalled" || status() === "unsupportedVersion" || status() === "disabled" || status() === "serviceUnavailable" || status() === "permissionDenied" || status() === "error"}>
        <View class="px-6 pb-6">
          <Alert
            variant={status() === "disabled" || status() === "serviceUnavailable" || status() === "permissionDenied" || status() === "error" ? "destructive" : "warning"}
            icon="triangle-alert"
          >
            <AlertTitle>
              <Text class="text-sm font-medium">
                {status() === "notInstalled"
                  ? t("wslc.env_not_installed_title")
                  : status() === "unsupportedVersion"
                    ? t("wslc.env_unsupported_title")
                    : status() === "disabled"
                      ? t("wslc.env_disabled_title")
                      : t("wslc.env_unavailable_title")}
              </Text>
            </AlertTitle>
            <Text class="text-xs text-muted-foreground">
              {status() === "notInstalled" ? t("wslc.env_not_installed_desc") : snap()?.diagnostic ?? ""}
            </Text>
            <AlertAction>
              <Button variant="outline" size="xs" onPress={() => void refresh()}>
                <Text>{t("common.retry")}</Text>
              </Button>
            </AlertAction>
          </Alert>
        </View>
      </If>

      <If when={status() === "standby"}>
        <View class="px-6 pb-6">
          <EmptyState
            icon="container"
            title={t("wslc.env_standby_title")}
            description={t("wslc.env_standby_desc")}
            action={
              <Button variant="default" size="sm" onPress={startDefaultSession}>
                <Text>{t("wslc.session_start_default")}</Text>
              </Button>
            }
          />
        </View>
      </If>

      <If when={status() === "ready"}>
        <View class="px-6 pb-2 flex-row items-center gap-3">
          <Text class="text-xs text-muted-foreground">{t("wslc.session_label")}</Text>
          <View class="w-56">
            <Select
              size="sm"
              items={accessibleSessions().map((s) => ({
                value: s.name,
                title: s.isDefault ? `${s.name} (${t("common.default")})` : s.name,
              }))}
              value={effectiveSession() || null}
              accessibilityLabel={t("wslc.session_label")}
              onChange={({ value }) => {
                if (value) session.set(value);
              }}
            />
          </View>
          <If when={sessions().length > accessibleSessions().length}>
            <Text class="text-xs text-warning">
              {t("overview.alert_wslc_inaccessible", { count: sessions().length - accessibleSessions().length })}
            </Text>
          </If>
        </View>

        <View class="flex-1 min-h-0 px-6 pb-6 gap-3">
          <If when={loadError()}>
            <Text class="text-xs text-destructive">{loadError() ?? ""}</Text>
          </If>
          <Tabs
            class="flex-1 min-h-0"
            value={tab()}
            onChange={({ value }) => navigate({ page: "wslc", tab: value as WslcTab })}
          >
            <View class="flex-row items-center justify-between gap-3 flex-wrap">
              <TabsList variant="line" overflow="scroll">
                <TabsTrigger value="containers" count={String(filtered("container").length)}>
                  {t("wslc.tab_containers")}
                </TabsTrigger>
                <TabsTrigger value="images" count={String(filtered("image").length)}>
                  {t("wslc.tab_images")}
                </TabsTrigger>
                <TabsTrigger value="volumes" count={String(filtered("volume").length)}>
                  {t("wslc.tab_volumes")}
                </TabsTrigger>
                <TabsTrigger value="networks" count={String(filtered("network").length)}>
                  {t("wslc.tab_networks")}
                </TabsTrigger>
                <TabsTrigger value="registries">{t("wslc.tab_registries")}</TabsTrigger>
              </TabsList>
            </View>

            <TabsContent value="containers" class="flex-1 min-h-0">
              <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-3">
                <View class="gap-3">
                  <Toolbar
                    searchValue={query()}
                    onSearchChange={(v) => query.set(v)}
                    actions={
                      <Button variant="default" size="sm" onPress={() => dialog.set("run")}>
                        <View class="flex-row items-center gap-1.5">
                          <AppIcon name="play" size={14} class="text-primary-foreground" />
                          <Text>{t("wslc.action_run")}</Text>
                        </View>
                      </Button>
                    }
                  />
                  <If when={loading() && wslcResources().length === 0}>
                    <LoadingState rows={3} />
                  </If>
                  <If
                    when={filtered("container").length > 0}
                    else={<EmptyState icon="container" title={t("common.no_results")} />}
                  >
                    <DataTable
                      columns={containerColumns()}
                      data={filtered("container")}
                      rowSelectable={false}
                      columnSelectable={false}
                      rowHeight={44}
                      style={{ height: Math.min(420, 36 + filtered("container").length * 44) }}
                      accessibilityLabel={t("wslc.tab_containers")}
                      onRowPress={onRowPress("container")}
                    />
                  </If>
                </View>
              </Scroll>
            </TabsContent>

            <TabsContent value="images" class="flex-1 min-h-0">
              <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-3">
                <View class="gap-3">
                  <Toolbar
                    searchValue={query()}
                    onSearchChange={(v) => query.set(v)}
                    actions={
                      <View class="flex-row items-center gap-2">
                        <Button variant="outline" size="sm" onPress={() => dialog.set("load")}>
                          <Text>{t("wslc.action_load")}</Text>
                        </Button>
                        <Button
                          variant="outline"
                          size="sm"
                          onPress={() => dialog.set(`save:${filtered("image").map((i) => i.name).join(",")}`)}
                        >
                          <Text>{t("wslc.action_save")}</Text>
                        </Button>
                        <Button variant="outline" size="sm" onPress={() => dialog.set("prune:image")}>
                          <Text>{t("wslc.action_prune")}</Text>
                        </Button>
                        <Button variant="default" size="sm" onPress={() => dialog.set("pull")}>
                          <Text>{t("wslc.action_pull")}</Text>
                        </Button>
                      </View>
                    }
                  />
                  <If
                    when={filtered("image").length > 0}
                    else={<EmptyState icon="layers" title={t("common.no_results")} />}
                  >
                    <DataTable
                      columns={imageColumns()}
                      data={filtered("image")}
                      rowSelectable={false}
                      columnSelectable={false}
                      rowHeight={40}
                      style={{ height: Math.min(420, 36 + filtered("image").length * 40) }}
                      accessibilityLabel={t("wslc.tab_images")}
                      onRowPress={onRowPress("image")}
                    />
                  </If>
                </View>
              </Scroll>
            </TabsContent>

            <TabsContent value="volumes" class="flex-1 min-h-0">
              <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-3">
                <View class="gap-3">
                  <Toolbar
                    searchValue={query()}
                    onSearchChange={(v) => query.set(v)}
                    actions={
                      <View class="flex-row items-center gap-2">
                        <Button variant="outline" size="sm" onPress={() => dialog.set("prune:volume")}>
                          <Text>{t("wslc.action_prune")}</Text>
                        </Button>
                        <Button variant="default" size="sm" onPress={() => dialog.set("volume")}>
                          <Text>{t("wslc.action_create_volume")}</Text>
                        </Button>
                      </View>
                    }
                  />
                  <If
                    when={filtered("volume").length > 0}
                    else={<EmptyState icon="hardDrive" title={t("common.no_results")} />}
                  >
                    <DataTable
                      columns={volumeColumns()}
                      data={filtered("volume")}
                      rowSelectable={false}
                      columnSelectable={false}
                      rowHeight={40}
                      style={{ height: Math.min(420, 36 + filtered("volume").length * 40) }}
                      accessibilityLabel={t("wslc.tab_volumes")}
                      onRowPress={onRowPress("volume")}
                    />
                  </If>
                </View>
              </Scroll>
            </TabsContent>

            <TabsContent value="networks" class="flex-1 min-h-0">
              <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-3">
                <View class="gap-3">
                  <Toolbar
                    searchValue={query()}
                    onSearchChange={(v) => query.set(v)}
                    actions={
                      <Button variant="default" size="sm" onPress={() => dialog.set("network")}>
                        <Text>{t("wslc.action_create_network")}</Text>
                      </Button>
                    }
                  />
                  <If
                    when={filtered("network").length > 0}
                    else={<EmptyState icon="network" title={t("common.no_results")} />}
                  >
                    <DataTable
                      columns={networkColumns()}
                      data={filtered("network")}
                      rowSelectable={false}
                      columnSelectable={false}
                      rowHeight={40}
                      style={{ height: Math.min(420, 36 + filtered("network").length * 40) }}
                      accessibilityLabel={t("wslc.tab_networks")}
                      onRowPress={onRowPress("network")}
                    />
                  </If>
                </View>
              </Scroll>
            </TabsContent>

            <TabsContent value="registries" class="flex-1 min-h-0">
              <Scroll class="flex-1 min-h-0" contentClass="gap-3 pt-3">
                <View class="gap-3">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-xs text-muted-foreground">{t("wslc.registries_note")}</Text>
                    <View class="flex-row items-center gap-2">
                      <Button variant="outline" size="sm" loading={credentialsLoading()} onPress={() => void loadCredentials()}>
                        <Text>{t("common.refresh")}</Text>
                      </Button>
                      <Button variant="default" size="sm" onPress={() => dialog.set("login")}>
                        <Text>{t("wslc.action_sign_in")}</Text>
                      </Button>
                    </View>
                  </View>
                  <If when={credentialsError()}>
                    <Text class="text-xs text-destructive">{credentialsError() ?? ""}</Text>
                  </If>
                  <If
                    when={credentials().length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("wslc.registries_empty_note")}</Text>}
                  >
                    <View class="gap-1.5">
                      <Each of={credentials()} key={(c) => `${c.store}:${c.server}:${c.username}`}>
                        {(cred) => (
                          <View class="flex-row items-center justify-between gap-3 rounded-lg border border-border-subtle bg-card px-3 py-2">
                            <View class="gap-0.5 min-w-0 flex-1">
                              <Text class="text-sm font-medium text-foreground truncate">{cred().server}</Text>
                              <Text class="text-xs text-muted-foreground truncate">
                                {cred().username}
                                {cred().displayName ? ` · ${cred().displayName}` : ""}
                                {" · "}
                                {cred().store === "file" ? t("wslc.registry_store_file") : t("wslc.registry_store_wincred")}
                              </Text>
                            </View>
                            <Button
                              variant="outline"
                              size="xs"
                              onPress={() => {
                                submit({ kind: "logout", session: effectiveSession(), server: cred().server });
                              }}
                            >
                              <Text>{t("wslc.action_sign_out")}</Text>
                            </Button>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              </Scroll>
            </TabsContent>
          </Tabs>
        </View>
      </If>

      <RunContainerDialog
        open={dialog() === "run"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <PullImageDialog
        open={dialog() === "pull"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <LoadImageDialog
        open={dialog() === "load"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <CreateVolumeDialog
        open={dialog() === "volume"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <CreateNetworkDialog
        open={dialog() === "network"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <RegistryLoginDialog
        open={dialog() === "login"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
      />
      <PruneDialog
        open={dialog() === "prune:image" || dialog() === "prune:volume"}
        onOpenChange={(o: boolean) => {
          if (!o) dialog.set(null);
        }}
        session={effectiveSession()}
        resourceKind={dialog() === "prune:volume" ? "volume" : "image"}
      />
      <If when={dialog()?.startsWith("push:")}>
        <PushImageDialog
          open={true}
          onOpenChange={(o: boolean) => {
            if (!o) dialog.set(null);
          }}
          session={effectiveSession()}
          initialRef={dialog()?.slice(5) ?? ""}
        />
      </If>
      <If when={dialog()?.startsWith("save:")}>
        <SaveImageDialog
          open={true}
          onOpenChange={(o: boolean) => {
            if (!o) dialog.set(null);
          }}
          session={effectiveSession()}
          images={(dialog()?.slice(5) ?? "").split(",").filter(Boolean)}
        />
      </If>
      <RemoveResourceDialog
        open={removeTarget() !== null}
        onOpenChange={(o: boolean) => {
          if (!o) removeTarget.set(null);
        }}
        session={effectiveSession()}
        resource={removeTarget()}
      />
      <If when={inspector()}>
        <ContainerInspectorSheet
          resource={inspector()}
          session={effectiveSession()}
          onClose={() => inspector.set(null)}
        />
      </If>
    </View>
  );
}

/** Props for {@link ContainerInspectorSheet}. */
export interface ContainerInspectorSheetProps {
  resource: WslcResource | null;
  session: string;
  onClose: () => void;
}

/** Resource inspector with kind-specific Logs/Stats plus Inspect JSON. */
export function ContainerInspectorSheet(props: ContainerInspectorSheetProps) {
  const tab = linkedSignal<"logs" | "inspect" | "stats">(() => {
    const kind = props.resource?.kind ?? "container";
    props.resource?.id;
    return kind === "container" ? "logs" : "inspect";
  });
  const logs = signal<string[]>([]);
  const logFilter = signal("");
  const follow = signal(true);
  const inspectJson = signal<string>("");
  const statsData = signal<WslcStats | null>(null);
  const error = signal<string | null>(null);
  const resourceKind = () => props.resource?.kind ?? "container";
  const isContainer = () => resourceKind() === "container";
  const containerId = () => props.resource?.id ?? "";
  const containerName = () => props.resource?.name || props.resource?.id || "";

  // Subscribe to container logs while the inspector is open and the window is focused.
  effect(() => {
    const id = containerId();
    if (!isContainer() || !id || !windowFocused()) return;
    untracked(() => {
      logs.set([]);
      error.set(null);
    });
    const stop = backend.subscribeLogs(props.session, id, 200, (msg) => {
      if (msg.kind === "lines" && msg.lines) {
        logs.update((prev) => {
          const next = [...prev, ...msg.lines!];
          return next.length > 2000 ? next.slice(next.length - 2000) : next;
        });
      } else if (msg.kind === "error" && msg.data) {
        error.set(msg.data);
      }
    });
    return () => {
      try {
        stop();
      } catch {
        // Stop is idempotent.
      }
    };
  });

  // Load inspect JSON for the selected resource kind.
  effect(() => {
    const id = containerId();
    const kind = resourceKind();
    if (!id || !windowFocused()) return;
    untracked(() => {
      inspectJson.set("");
      error.set(null);
    });
    let disposed = false;
    const load = async () => {
      try {
        const data = await backend.inspectWslcResource(props.session, kind, id);
        if (!disposed) inspectJson.set(JSON.stringify(data, null, 2));
      } catch (err) {
        if (!disposed) inspectJson.set(formatError(err));
      }
    };
    void load();
    return () => {
      disposed = true;
    };
  });

  effect(() => {
    const id = containerId();
    const active = isContainer() && !!id && tab() === "stats" && windowFocused();
    untracked(() => {
      statsData.set(null);
      error.set(null);
    });
    if (!active) return;
    let disposed = false;
    const load = async () => {
      try {
        const list = await backend.containerStats(props.session, id);
        if (!disposed) {
          statsData.set(list[0] ?? null);
        }
      } catch (err) {
        if (!disposed) error.set(formatError(err));
      }
    };
    void load();
    const timer = setInterval(() => void load(), 2000);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  });

  const filteredLogs = () => {
    const q = logFilter().trim().toLowerCase();
    if (!q) return logs();
    return logs().filter((l) => l.toLowerCase().includes(q));
  };

  return (
    <Sheet open={!!props.resource} onOpenChange={({ open }) => { if (!open) props.onClose(); }}>
      <SheetContent side="right" style={{ top: TITLE_BAR_HEIGHT }} class="w-[600px] max-w-none">
        <SheetHeader>
          <SheetTitle>
            <Text class="text-base font-semibold text-foreground">{containerName()}</Text>
          </SheetTitle>
          <SheetDescription>
            <Text class="text-xs font-mono text-muted-foreground">
              {resourceKind()} · {containerId()}
            </Text>
          </SheetDescription>
        </SheetHeader>
        <If when={error()}>
          <Text class="text-xs text-destructive pb-2">{error() ?? ""}</Text>
        </If>
        <Tabs
          class="flex-1 min-h-0"
          value={tab()}
          onChange={({ value }) => tab.set(value as "logs" | "inspect" | "stats")}
        >
          <TabsList variant="line" overflow="scroll">
            <If when={isContainer()}>
              <TabsTrigger value="logs">{t("wslc.inspector_logs")}</TabsTrigger>
            </If>
            <TabsTrigger value="inspect">{t("wslc.inspector_inspect")}</TabsTrigger>
            <If when={isContainer()}>
              <TabsTrigger value="stats">{t("wslc.inspector_stats")}</TabsTrigger>
            </If>
          </TabsList>
          <If when={isContainer()}>
            <TabsContent value="logs" class="flex-1 min-h-0">
              <View class="flex-1 min-h-0 flex-col gap-2 pt-3">
                <View class="flex-row items-center gap-2">
                  <View class="flex-1">
                    <Input
                      size="sm"
                      value={logFilter()}
                      placeholder={t("wslc.inspector_search_logs")}
                      accessibilityLabel={t("wslc.inspector_search_logs")}
                      cleanable
                      onChange={({ value }) => logFilter.set(value)}
                    />
                  </View>
                  <Button variant="outline" size="sm" onPress={() => follow.set(!follow())}>
                    <Text>{follow() ? t("wslc.inspector_follow") : t("wslc.inspector_bottom")}</Text>
                  </Button>
                </View>
                <If
                  when={filteredLogs().length > 0}
                  else={<Text class="text-xs text-muted-foreground py-6 text-center">{t("wslc.inspector_empty_logs")}</Text>}
                >
                  <CodeBlock
                    title={t("wslc.inspector_logs")}
                    code={filteredLogs().join("\n")}
                    fill
                    follow={follow()}
                    class="flex-1 min-h-0"
                  />
                </If>
              </View>
            </TabsContent>
            <TabsContent value="stats" class="flex-1 min-h-0">
              <View class="flex-1 min-h-0 flex-col gap-2 pt-3">
                <If
                  when={statsData()}
                  else={<Text class="text-xs text-muted-foreground py-6 text-center">{t("wslc.inspector_empty_logs")}</Text>}
                >
                  <View class="rounded-xl border border-border bg-card p-4 gap-2">
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("wslc.stats_cpu")}</Text>
                      <Text class="text-xs font-mono text-foreground">{statsData()?.cpuPercent ?? "0%"}</Text>
                    </View>
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("wslc.stats_memory")}</Text>
                      <Text class="text-xs font-mono text-foreground">
                        {(statsData()?.memUsage ?? "—") + " (" + (statsData()?.memPercent ?? "0%") + ")"}
                      </Text>
                    </View>
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("wslc.stats_net")}</Text>
                      <Text class="text-xs font-mono text-foreground">{statsData()?.netIo ?? "—"}</Text>
                    </View>
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("wslc.stats_block")}</Text>
                      <Text class="text-xs font-mono text-foreground">{statsData()?.blockIo ?? "—"}</Text>
                    </View>
                    <View class="flex-row items-center justify-between">
                      <Text class="text-xs text-muted-foreground">{t("wslc.stats_pids")}</Text>
                      <Text class="text-xs font-mono text-foreground">{statsData()?.pids ?? "0"}</Text>
                    </View>
                  </View>
                </If>
              </View>
            </TabsContent>
          </If>
          <TabsContent value="inspect" class="flex-1 min-h-0">
            <View class="flex-1 min-h-0 flex-col pt-3">
              <CodeBlock title={containerName()} code={inspectJson() || "{}"} fill class="flex-1 min-h-0" />
            </View>
          </TabsContent>
        </Tabs>
      </SheetContent>
    </Sheet>
  );
}
