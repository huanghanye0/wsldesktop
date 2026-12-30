// DistroDetail: per-distro overview, actions, autostart, and embedded /etc/wsl.conf editor.
import { Scroll, signal, Text, View } from "nsh";
import { Alert, AlertAction, AlertTitle, Button, Tabs, TabsContent, TabsList, TabsTrigger } from "nsh-ui";
import { t } from "nsh/i18n";
import { guardAction, navigate } from "../app/navigation";
import { formatBytes } from "../lib/format";
import { backend, patchSettings, settings, wsl } from "../store/appStore";
import { AppIcon } from "../ui/AppIcon";
import { KeyValueList } from "../ui/Detail";
import { PageHeader, PageSection } from "../ui/Layout";
import { distroStateLabel, distroStateTone } from "../ui/StatusBadge";
import { toastError, toastInfo } from "../ui/Toast";
import { ConfigEditor } from "./ConfigEditor";
import { openTerminalTab } from "./TerminalDock";
import {
  CloneDialog,
  CompactDialog,
  ExportDialog,
  MoveDialog,
  UnregisterDialog,
} from "./WslActionDialogs";

/** Props for {@link DistroDetailPage}. */
export interface DistroDetailPageProps {
  name: string;
}

/** Distribution detail page. */
export function DistroDetailPage(props: DistroDetailPageProps) {
  const tab = signal("overview");
  const dialog = signal<string | null>(null);
  const distro = () => (wsl()?.distros ?? []).find((d) => d.name === props.name) ?? null;
  const running = () => (distro()?.state ?? "").toLowerCase() === "running";
  const isAutostart = () => (settings()?.autostartWslDistros ?? []).includes(props.name);

  const submit = (request: Parameters<typeof backend.wslAction>[0]) => {
    try {
      backend.wslAction(request);
      toastInfo(t("wsl.action_submitted"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const toggleAutostart = async () => {
    const cur = settings();
    if (!cur) return;
    const list = cur.autostartWslDistros.includes(props.name)
      ? cur.autostartWslDistros.filter((n) => n !== props.name)
      : [...cur.autostartWslDistros, props.name];
    try {
      await patchSettings({ autostartWslDistros: list });
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const openInstallDir = async () => {
    const path = distro()?.basePath;
    if (!path) return;
    try {
      backend.openDirectory(path);
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const openLinuxFiles = async () => {
    const path = `\\\\wsl.localhost\\${props.name}`;
    try {
      backend.openDirectory(path);
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const openTerminal = () => {
    const profile = settings()?.terminalProfile;
    const target = { kind: "wslDistro", distro: props.name };
    if (!profile || profile.kind === "integrated") {
      openTerminalTab(target);
      return;
    }
    void backend
      .openExternalTerminal(target, profile.kind, profile.template ?? null)
      .catch((err) => toastError(t("common.error"), err));
  };

  return (
    <Scroll class="flex-1 min-h-0" contentClass="gap-5 p-6">
      <PageHeader
        title={props.name}
        backLabel={t("common.back")}
        onBack={() => navigate({ page: "distros" })}
        badge={
          distro()
            ? { label: distroStateLabel(distro()!.state), variant: distroStateTone(distro()!.state) === "success" ? "success" : distroStateTone(distro()!.state) === "destructive" ? "destructive" : "secondary" }
            : undefined
        }
        actions={
          <If when={distro()}>
            <View class="flex-row items-center gap-2">
              <If when={running()}>
                <Button variant="outline" size="sm" onPress={() => submit({ kind: "stop", name: props.name })}>
                  <Text>{t("common.stop")}</Text>
                </Button>
              </If>
              <If when={!running()}>
                <Button variant="default" size="sm" onPress={() => submit({ kind: "start", name: props.name })}>
                  <Text>{t("common.start")}</Text>
                </Button>
              </If>
              <Button variant="outline" size="sm" onPress={() => submit({ kind: "restart", name: props.name })}>
                <Text>{t("common.restart")}</Text>
              </Button>
              <Button variant="outline" size="sm" onPress={openTerminal}>
                <View class="flex-row items-center gap-1.5">
                  <AppIcon name="terminal" size={14} />
                  <Text>{t("wsl.action_terminal")}</Text>
                </View>
              </Button>
            </View>
          </If>
        }
      />

      <If when={!distro()}>
        <Alert variant="warning" icon="triangle-alert">
          <AlertTitle>
            <Text class="text-sm font-medium">{t("wsl.empty_title")}</Text>
          </AlertTitle>
          <AlertAction>
            <Button variant="outline" size="xs" onPress={() => navigate({ page: "distros" })}>
              <Text>{t("common.back")}</Text>
            </Button>
          </AlertAction>
        </Alert>
      </If>

      <If when={distro()}>
        <Tabs
          value={tab()}
          onChange={({ value }) =>
            guardAction(() => tab.set(value))
          }
        >
          <TabsList variant="line" overflow="scroll">
            <TabsTrigger value="overview">{t("wsl.detail_overview_tab")}</TabsTrigger>
            <TabsTrigger value="config">{t("wsl.detail_config_tab")}</TabsTrigger>
          </TabsList>
          <TabsContent value="overview">
            <View class="gap-5 pt-4">
              <If when={distro()?.isManaged}>
                <Alert variant="warning" icon="triangle-alert">
                  <AlertTitle>
                    <Text class="text-sm font-medium">{t("wsl.detail_managed_warning")}</Text>
                  </AlertTitle>
                </Alert>
              </If>
              <If when={distro()?.isOrphaned}>
                <Alert variant="destructive" icon="triangle-alert">
                  <AlertTitle>
                    <Text class="text-sm font-medium">{t("wsl.detail_orphaned_warning")}</Text>
                  </AlertTitle>
                </Alert>
              </If>

              <PageSection title={t("wsl.detail_overview_tab")}>
                <View class="rounded-xl border border-border bg-card p-4">
                  <KeyValueList
                    items={[
                      { label: t("wsl.col_state"), value: distroStateLabel(distro()?.state ?? "") },
                      { label: t("wsl.col_version"), value: `WSL ${distro()?.version ?? ""}` },
                      { label: t("wsl.detail_uid"), value: String(distro()?.defaultUid ?? "—"), mono: true },
                      { label: t("wsl.detail_base_path"), value: distro()?.basePath ?? "—", mono: true },
                      { label: t("wsl.detail_disk_path"), value: distro()?.diskPath ?? "—", mono: true },
                      { label: t("wsl.detail_registry_id"), value: distro()?.registryId ?? "—", mono: true },
                      { label: t("wsl.col_allocated"), value: formatBytes(distro()?.allocatedBytes ?? 0) },
                      {
                        label: t("wsl.col_disk_usage"),
                        value: `${formatBytes(distro()?.logicalBytes ?? 0)} / ${formatBytes(distro()?.capacityBytes ?? 0)}`,
                      },
                      { label: t("wsl.col_vhdx_mode"), value: distro()?.isSparse ? t("wsl.mode_sparse") : distro()?.isFixed ? t("wsl.mode_fixed") : t("wsl.mode_dynamic") },
                      { label: t("wsl.detail_flavor"), value: distro()?.flavor ?? "—" },
                      {
                        label: t("wsl.detail_autostart"),
                        value: isAutostart() ? t("common.enabled") : t("common.disabled"),
                      },
                      {
                        label: t("wsl.detail_keepalive_active"),
                        value: distro()?.keepaliveActive ? t("common.enabled") : t("common.disabled"),
                      },
                    ]}
                  />
                </View>
              </PageSection>

              <PageSection title={t("common.actions")}>
                <View class="flex-row flex-wrap gap-2">
                  <Button variant="outline" size="sm" onPress={() => submit({ kind: "setDefault", name: props.name })}>
                    <Text>{t("wsl.action_set_default")}</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={() => dialog.set("export")}>
                    <Text>{t("wsl.action_export")}</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={() => dialog.set("clone")}>
                    <Text>{t("wsl.action_clone")}</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={() => dialog.set("move")}>
                    <Text>{t("wsl.action_move")}</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={() => dialog.set("compact")}>
                    <Text>{t("wsl.action_compact")}</Text>
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    onPress={() => submit({ kind: "setSparse", name: props.name, sparse: !(distro()?.isSparse ?? false) })}
                  >
                    <Text>{distro()?.isSparse ? t("wsl.action_sparse_disable") : t("wsl.action_sparse_enable")}</Text>
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!distro()?.basePath}
                    onPress={() => void openInstallDir()}
                  >
                    <Text>{t("wsl.action_open_install_dir")}</Text>
                  </Button>
                  <Button variant="outline" size="sm" onPress={() => void openLinuxFiles()}>
                    <Text>{t("wsl.action_open_linux_files")}</Text>
                  </Button>
                  <Button
                    variant={isAutostart() ? "secondary" : "outline"}
                    size="sm"
                    onPress={() => void toggleAutostart()}
                  >
                    <Text>{t("wsl.detail_autostart")}</Text>
                  </Button>
                  <Button variant="destructive" size="sm" onPress={() => dialog.set("unregister")}>
                    <Text>{t("wsl.action_unregister")}</Text>
                  </Button>
                </View>
                <Text class="text-xs text-muted-foreground">{t("wsl.detail_autostart_desc")}</Text>
              </PageSection>
            </View>
          </TabsContent>
          <TabsContent value="config">
            <View class="pt-4">
              <ConfigEditor target="wslConf" distroName={props.name} />
            </View>
          </TabsContent>
        </Tabs>
      </If>

      <If when={dialog() === "export"}>
        <ExportDialog open={true} distroName={props.name} onOpenChange={(o: boolean) => { if (!o) dialog.set(null); }} />
      </If>
      <If when={dialog() === "clone"}>
        <CloneDialog open={true} distroName={props.name} onOpenChange={(o: boolean) => { if (!o) dialog.set(null); }} />
      </If>
      <If when={dialog() === "move"}>
        <MoveDialog open={true} distroName={props.name} onOpenChange={(o: boolean) => { if (!o) dialog.set(null); }} />
      </If>
      <If when={dialog() === "compact"}>
        <CompactDialog open={true} distroName={props.name} onOpenChange={(o: boolean) => { if (!o) dialog.set(null); }} />
      </If>
      <If when={dialog() === "unregister"}>
        <UnregisterDialog open={true} distroName={props.name} onOpenChange={(o: boolean) => { if (!o) dialog.set(null); }} />
      </If>
    </Scroll>
  );
}
