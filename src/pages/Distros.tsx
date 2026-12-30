// Distros page: searchable/filterable/sortable DataTable plus actions and dialogs.
import { computed, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Alert, AlertAction, AlertDescription, AlertTitle, Button, DataTable, DropdownMenu, DropdownMenuItem, DropdownMenuSeparator, Progress } from "nsh-ui";
import type { DataTableColumn, DataTablePress } from "nsh-ui";
import type { WslDistro } from "wsldesktop-native";
import { AppIcon } from "../ui/AppIcon";
import { EmptyState, PageHeader } from "../ui/Layout";
import { Toolbar } from "../ui/Toolbar";
import { StatusBadge, distroStateLabel, distroStateTone } from "../ui/StatusBadge";
import { backend, settings, wsl } from "../store/appStore";
import { navigate } from "../app/navigation";
import { openTerminalTab } from "./TerminalDock";
import { formatBytes, percentOf } from "../lib/format";
import { toastInfo, toastError } from "../ui/Toast";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { t as translate } from "nsh/i18n";
import { InstallDialog } from "./InstallDialog";
import {
  CloneDialog,
  CompactDialog,
  ExportDialog,
  MoveDialog,
  ShutdownDialog,
  SimpleConfirmDialog,
  UnregisterDialog,
} from "./WslActionDialogs";

interface DistroRow {
  name: string;
  version: string;
  state: string;
  stateTone: "success" | "secondary" | "warning" | "destructive" | "info";
  defaultBadge: boolean;
  managed: boolean;
  orphaned: boolean;
  allocated: string;
  allocatedBytes: number;
  diskLabel: string;
  diskPercent: number;
  mode: string;
}

function toRow(d: WslDistro): DistroRow {
  const logical = d.logicalBytes ?? 0;
  const capacity = d.capacityBytes ?? 0;
  const pct = capacity > 0 ? percentOf(logical, capacity) : 0;
  const mode = d.isSparse
    ? translate("wsl.mode_sparse")
    : d.isFixed
      ? translate("wsl.mode_fixed")
      : translate("wsl.mode_dynamic");
  return {
    name: d.name,
    version: `WSL ${d.version}`,
    state: d.state,
    stateTone: distroStateTone(d.state),
    defaultBadge: d.isDefault,
    managed: d.isManaged,
    orphaned: d.isOrphaned,
    allocated: formatBytes(d.allocatedBytes ?? 0),
    allocatedBytes: d.allocatedBytes ?? 0,
    diskLabel: capacity > 0 ? `${formatBytes(logical)} / ${formatBytes(capacity)}` : formatBytes(logical),
    diskPercent: pct,
    mode,
  };
}

/** WSL distributions list page. */
export function DistrosPage() {
  const query = signal("");
  const filter = signal("all");
  const sort = signal("name");
  const installOpen = signal(false);
  const shutdownOpen = signal(false);
  const updateOpen = signal(false);
  const featuresOpen = signal(false);
  const selectedAction = signal<{ kind: string; name: string } | null>(null);
  const migrationConfirm = signal<
    | { action: "resumeMigration" | "rollbackMigration" | "cleanupMigration"; id: string }
    | null
  >(null);

  const distros = () => wsl()?.distros ?? [];
  const envStatus = () => wsl()?.status ?? "ready";
  const isRefreshing = signal(false);

  const rows = computed<DistroRow[]>(() => {
    const q = query().trim().toLowerCase();
    const f = filter();
    const s = sort();
    let list = distros().map(toRow);
    if (q) {
      list = list.filter((r) => r.name.toLowerCase().includes(q));
    }
    if (f === "running") list = list.filter((r) => r.state.toLowerCase() === "running");
    else if (f === "stopped") list = list.filter((r) => r.state.toLowerCase() === "stopped");
    else if (f === "managed") list = list.filter((r) => r.managed);
    else if (f === "orphaned") list = list.filter((r) => r.orphaned);
    if (s === "state") {
      list = [...list].sort((a, b) => a.state.localeCompare(b.state) || a.name.localeCompare(b.name));
    } else if (s === "disk") {
      list = [...list].sort((a, b) => b.allocatedBytes - a.allocatedBytes || a.name.localeCompare(b.name));
    } else {
      list = [...list].sort((a, b) => {
        if (a.defaultBadge !== b.defaultBadge) return a.defaultBadge ? -1 : 1;
        if (a.managed !== b.managed) return a.managed ? 1 : -1;
        if (a.orphaned !== b.orphaned) return a.orphaned ? 1 : -1;
        return a.name.localeCompare(b.name);
      });
    }
    return list;
  });

  const refresh = async () => {
    isRefreshing.set(true);
    try {
      await backend.refreshWsl();
    } catch (err) {
      toastError(t("common.error"), err);
    } finally {
      isRefreshing.set(false);
    }
  };

  const submitAction = (request: Parameters<typeof backend.wslAction>[0]) => {
    try {
      backend.wslAction(request);
      toastInfo(t("wsl.action_submitted"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const openAction = (kind: string, name: string) => {
    if (kind === "start" || kind === "stop" || kind === "restart" || kind === "setDefault" || kind === "compact" || kind === "setSparse") {
      if (kind === "compact") {
        selectedAction.set({ kind: "compact", name });
        return;
      }
      if (kind === "setSparse") {
        const d = distros().find((x) => x.name === name);
        submitAction({ kind: "setSparse", name, sparse: !(d?.isSparse ?? false) });
        return;
      }
      submitAction({ kind, name });
      return;
    }
    selectedAction.set({ kind, name });
  };

  const columns = (): DataTableColumn[] => [
    {
      key: "name",
      title: t("wsl.col_name"),
      width: 240,
      grow: 2,
      sortable: true,
      renderCell: (cell) => {
        const row = rows()[cell.row];
        if (!row) return null;
        return (
          <View class="flex-row items-center gap-2 min-w-0">
            <Text class="text-sm font-medium text-foreground truncate">{row.name}</Text>
            <If when={row.defaultBadge}>
              <StatusBadge label={t("wsl.badge_default")} tone="info" />
            </If>
            <If when={row.managed}>
              <StatusBadge label={t("wsl.badge_managed")} tone="warning" />
            </If>
            <If when={row.orphaned}>
              <StatusBadge label={t("wsl.badge_orphaned")} tone="destructive" />
            </If>
          </View>
        );
      },
    },
    { key: "version", title: t("wsl.col_version"), width: 80 },
    {
      key: "state",
      title: t("wsl.col_state"),
      width: 110,
      sortable: true,
      renderCell: (cell) => {
        const row = rows()[cell.row];
        if (!row) return null;
        return <StatusBadge label={distroStateLabel(row.state)} tone={row.stateTone} />;
      },
    },
    {
      key: "diskLabel",
      title: t("wsl.col_disk_usage"),
      width: 200,
      grow: 1,
      renderCell: (cell) => {
        const row = rows()[cell.row];
        if (!row) return null;
        return (
          <View class="gap-1 pr-2">
            <Text class="text-xs text-foreground tabular-nums">{row.diskLabel}</Text>
            <Progress value={row.diskPercent} trackClass="h-1 bg-muted" indicatorClass="bg-primary" />
          </View>
        );
      },
    },
    { key: "allocated", title: t("wsl.col_allocated"), width: 100, sortable: true },
    { key: "mode", title: t("wsl.col_vhdx_mode"), width: 90 },
    {
      key: "actions",
      title: t("wsl.col_actions"),
      width: 56,
      selectable: false,
      renderCell: (cell) => {
        const row = rows()[cell.row];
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
            <DropdownMenuItem
              disabled={row.state.toLowerCase() === "running"}
              onSelect={() => openAction("start", row.name)}
            >
              <Text>{t("common.start")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={row.state.toLowerCase() !== "running"}
              onSelect={() => openAction("stop", row.name)}
            >
              <Text>{t("common.stop")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("restart", row.name)}>
              <Text>{t("common.restart")}</Text>
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              onSelect={() => {
                const profile = settings()?.terminalProfile;
                const target = { kind: "wslDistro", distro: row.name };
                if (!profile || profile.kind === "integrated") {
                  openTerminalTab(target);
                } else {
                  void backend
                    .openExternalTerminal(target, profile.kind, profile.template ?? null)
                    .catch((err) => toastError(t("common.error"), err));
                }
              }}
            >
              <Text>{t("wsl.action_terminal")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("setDefault", row.name)}>
              <Text>{t("wsl.action_set_default")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("export", row.name)}>
              <Text>{t("wsl.action_export")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("clone", row.name)}>
              <Text>{t("wsl.action_clone")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("move", row.name)}>
              <Text>{t("wsl.action_move")}</Text>
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => openAction("compact", row.name)}>
              <Text>{t("wsl.action_compact")}</Text>
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              variant="destructive"
              onSelect={() => openAction("unregister", row.name)}
            >
              <Text>{t("wsl.action_unregister")}</Text>
            </DropdownMenuItem>
          </DropdownMenu>
        );
      },
    },
  ];

  const onRowPress = (e: DataTablePress) => {
    const row = rows()[e.row];
    if (!row) return;
    if (e.column !== undefined && e.column !== null && columns()[e.column]?.key === "actions") return;
    navigate({ page: "distro", name: row.name });
  };

  const selected = () => selectedAction();
  const clearSelected = () => selectedAction.set(null);

  return (
    <View class="flex-1 min-h-0">
      <View class="p-6 pb-3 gap-4">
        <PageHeader
          title={t("wsl.title")}
          description={t("wsl.description")}
          actions={
            <View class="flex-row items-center gap-2">
              <Button variant="outline" size="sm" onPress={() => shutdownOpen.set(true)}>
                <View class="flex-row items-center gap-1.5">
                  <AppIcon name="power" size={14} />
                  <Text>{t("wsl.action_shutdown_all")}</Text>
                </View>
              </Button>
              <DropdownMenu
                size="sm"
                trigger={
                  <Button variant="outline" size="sm">
                    <View class="flex-row items-center gap-1.5">
                      <AppIcon name="wrench" size={14} />
                      <Text>{t("common.actions")}</Text>
                    </View>
                  </Button>
                }
              >
                <DropdownMenuItem onSelect={() => updateOpen.set(true)}>
                  <Text>{t("wsl.action_update_wsl")}</Text>
                </DropdownMenuItem>
                <DropdownMenuItem onSelect={() => featuresOpen.set(true)}>
                  <Text>{t("wsl.action_enable_features")}</Text>
                </DropdownMenuItem>
              </DropdownMenu>
              <Button variant="default" size="sm" onPress={() => installOpen.set(true)}>
                <View class="flex-row items-center gap-1.5">
                  <AppIcon name="plus" size={14} />
                  <Text>{t("wsl.action_install")}</Text>
                </View>
              </Button>
            </View>
          }
        />
        <Toolbar
          searchValue={query()}
          searchPlaceholder={t("wsl.search_placeholder")}
          onSearchChange={(v) => query.set(v)}
          filters={[
            {
              value: filter(),
              accessibilityLabel: t("common.filter"),
              widthClass: "w-40",
              items: [
                { value: "all", title: t("wsl.filter_all") },
                { value: "running", title: t("wsl.filter_running") },
                { value: "stopped", title: t("wsl.filter_stopped") },
                { value: "managed", title: t("wsl.filter_managed") },
                { value: "orphaned", title: t("wsl.filter_orphaned") },
              ],
              onChange: (v) => filter.set(v),
            },
            {
              value: sort(),
              accessibilityLabel: t("common.sort"),
              widthClass: "w-36",
              items: [
                { value: "name", title: t("wsl.sort_name") },
                { value: "state", title: t("wsl.sort_state") },
                { value: "disk", title: t("wsl.sort_disk") },
              ],
              onChange: (v) => sort.set(v),
            },
          ]}
          onRefresh={() => void refresh()}
          refreshing={isRefreshing()}
        />
      </View>

      <View class="flex-1 min-h-0 px-6 pb-6 gap-3">
        <If when={envStatus() === "notInstalled"}>
          <Alert variant="warning" icon="triangle-alert">
            <AlertTitle>
              <Text class="text-sm font-medium">{t("wsl.env_not_installed_title")}</Text>
            </AlertTitle>
            <AlertDescription>
              <Text class="text-xs text-muted-foreground">{t("wsl.env_not_installed_desc")}</Text>
            </AlertDescription>
            <AlertAction>
              <Button variant="outline" size="xs" onPress={() => featuresOpen.set(true)}>
                <Text>{t("wsl.action_enable_features")}</Text>
              </Button>
            </AlertAction>
          </Alert>
        </If>
        <If when={(wsl()?.migrations ?? []).length > 0}>
          <Alert variant="warning" icon="triangle-alert">
            <AlertTitle>
              <Text class="text-sm font-medium">{t("wsl.move_recovery_title")}</Text>
            </AlertTitle>
            <AlertDescription>
              <View class="gap-1.5 mt-1">
                <Each of={wsl()?.migrations ?? []} key={(m) => m.id}>
                  {(m) => (
                    <View class="flex-row items-center justify-between gap-2">
                      <Text class="text-xs text-foreground truncate">
                        {m().sourceName} → {m().targetName || m().targetLocation} · {m().phase}
                        {m().error ? ` · ${m().error}` : ""}
                      </Text>
                      <View class="flex-row items-center gap-1.5 shrink-0">
                        <Button
                          variant="outline"
                          size="xs"
                          onPress={() => migrationConfirm.set({ action: "resumeMigration", id: m().id })}
                        >
                          <Text>{t("wsl.move_resume")}</Text>
                        </Button>
                        <Button
                          variant="outline"
                          size="xs"
                          onPress={() => migrationConfirm.set({ action: "rollbackMigration", id: m().id })}
                        >
                          <Text>{t("wsl.move_rollback")}</Text>
                        </Button>
                        <Button
                          variant="ghost"
                          size="xs"
                          onPress={() => migrationConfirm.set({ action: "cleanupMigration", id: m().id })}
                        >
                          <Text>{t("wsl.move_cleanup")}</Text>
                        </Button>
                      </View>
                    </View>
                  )}
                </Each>
              </View>
            </AlertDescription>
          </Alert>
        </If>
        <If when={envStatus() === "serviceUnavailable" || envStatus() === "error"}>
          <Alert variant="destructive" icon="triangle-alert">
            <AlertTitle>
              <Text class="text-sm font-medium">{t("wsl.env_unavailable_title")}</Text>
            </AlertTitle>
            <AlertDescription>
              <Text class="text-xs text-muted-foreground">{wsl()?.diagnostic ?? ""}</Text>
            </AlertDescription>
          </Alert>
        </If>
        <If
          when={rows().length > 0}
          else={
            <EmptyState
              icon="boxes"
              title={t("wsl.empty_title")}
              description={t("wsl.empty_desc")}
              action={
                <Button variant="default" size="sm" onPress={() => installOpen.set(true)}>
                  <Text>{t("wsl.action_install")}</Text>
                </Button>
              }
            />
          }
        >
          <DataTable
            class="flex-1 min-h-0"
            columns={columns()}
            data={rows()}
            rowSelectable={false}
            columnSelectable={false}
            rowHeight={42}
            accessibilityLabel={t("wsl.title")}
            sort={sort() === "name" ? { key: "name", direction: "ascending" } : sort() === "state" ? { key: "state", direction: "ascending" } : { key: "allocated", direction: "descending" }}
            onRowPress={onRowPress}
            onRowActivate={({ row }) => {
              const r = rows()[row];
              if (r) navigate({ page: "distro", name: r.name });
            }}
            onSortChange={({ sort: next }) => {
              if (!next) return;
              if (next.key === "allocated") sort.set("disk");
              else if (next.key === "state") sort.set("state");
              else sort.set("name");
            }}
          />
        </If>
      </View>

      <InstallDialog open={installOpen()} onOpenChange={(o: boolean) => installOpen.set(o)} />
      <ShutdownDialog open={shutdownOpen()} onOpenChange={(o: boolean) => shutdownOpen.set(o)} />
      <SimpleConfirmDialog
        open={updateOpen()}
        onOpenChange={(o: boolean) => updateOpen.set(o)}
        title={t("wsl.action_update_wsl")}
        description={t("wsl.elevated_uac_note")}
        confirmLabel={t("common.continue")}
        onConfirm={() => submitAction({ kind: "updateWsl" })}
      />
      <SimpleConfirmDialog
        open={featuresOpen()}
        onOpenChange={(o: boolean) => featuresOpen.set(o)}
        title={t("wsl.action_enable_features")}
        description={t("wsl.elevated_uac_note")}
        confirmLabel={t("common.continue")}
        onConfirm={() => submitAction({ kind: "enableFeatures" })}
      />
      <ConfirmDialog
        open={migrationConfirm() !== null}
        onOpenChange={(o: boolean) => {
          if (!o) migrationConfirm.set(null);
        }}
        title={
          migrationConfirm()?.action === "rollbackMigration"
            ? t("wsl.move_rollback")
            : migrationConfirm()?.action === "cleanupMigration"
              ? t("wsl.move_cleanup")
              : t("wsl.move_resume")
        }
        description={
          migrationConfirm()?.action === "rollbackMigration"
            ? t("wsl.move_rollback_desc")
            : migrationConfirm()?.action === "cleanupMigration"
              ? t("wsl.move_cleanup_desc")
              : t("wsl.move_resume_desc")
        }
        confirmLabel={t("common.confirm")}
        danger={
          migrationConfirm()?.action === "rollbackMigration" ||
          migrationConfirm()?.action === "cleanupMigration"
        }
        onConfirm={() => {
          const pending = migrationConfirm();
          if (pending) {
            submitAction({ kind: pending.action, name: pending.id });
          }
          migrationConfirm.set(null);
        }}
      />

      <If when={selected()?.kind === "export"}>
        <ExportDialog
          open={true}
          distroName={selected()?.name ?? ""}
          onOpenChange={(o: boolean) => {
            if (!o) clearSelected();
          }}
        />
      </If>
      <If when={selected()?.kind === "clone"}>
        <CloneDialog
          open={true}
          distroName={selected()?.name ?? ""}
          onOpenChange={(o: boolean) => {
            if (!o) clearSelected();
          }}
        />
      </If>
      <If when={selected()?.kind === "move"}>
        <MoveDialog
          open={true}
          distroName={selected()?.name ?? ""}
          onOpenChange={(o: boolean) => {
            if (!o) clearSelected();
          }}
        />
      </If>
      <If when={selected()?.kind === "compact"}>
        <CompactDialog
          open={true}
          distroName={selected()?.name ?? ""}
          onOpenChange={(o: boolean) => {
            if (!o) clearSelected();
          }}
        />
      </If>
      <If when={selected()?.kind === "unregister"}>
        <UnregisterDialog
          open={true}
          distroName={selected()?.name ?? ""}
          onOpenChange={(o: boolean) => {
            if (!o) clearSelected();
          }}
        />
      </If>
    </View>
  );
}
