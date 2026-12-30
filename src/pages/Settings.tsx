// Settings page: General, Desktop & Startup, Configuration, Diagnostics, Updates, About.
import { appInfo, effect, linkedSignal, openUrl, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { FileDialog } from "nsh/desktop";
import {
  Alert,
  AlertTitle,
  Badge,
  Button,
  Checkbox,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Progress,
  RadioGroup,
  RadioGroupItem,
  Select,
  Switch,
} from "nsh-ui";
import * as Updater from "nsh/updater";
import type { AppUpdate } from "nsh/updater";
import { AppIcon } from "../ui/AppIcon";
import { AppLogo } from "../ui/AppLogo";
import { PageHeader, PageSection, EmptyState } from "../ui/Layout";
import { SettingsRow, FormField, DialogBody } from "../ui/Form";
import { KeyValueList } from "../ui/Detail";
import { backend, hostStatus, patchSettings, settings, wsl } from "../store/appStore";
import { guardAction, type SettingsSection } from "../app/navigation";
import { formatBytes, formatTime } from "../lib/format";
import { formatError } from "../lib/errors";
import { validateTerminalTemplate } from "../lib/validation";
import { toastError, toastInfo, toastSuccess } from "../ui/Toast";
import { ConfigEditor, type ConfigTargetKind } from "./ConfigEditor";
import { APP_NAME, GITHUB_REPO_URL, GITHUB_RELEASES_URL } from "../lib/constants";

/** Props for {@link SettingsPage}. */
export interface SettingsPageProps {
  initialSection?: SettingsSection;
}

/** Settings page with vertical section navigation. */
export function SettingsPage(props: SettingsPageProps) {
  const section = linkedSignal<SettingsSection>(() => props.initialSection ?? "general");
  const cfgTarget = signal<ConfigTargetKind>("wslconfig");
  const cfgDistro = signal("");
  const diagDialog = signal(false);
  const exportAnonymize = signal(true);
  const exportPath = signal("");
  const exporting = signal(false);
  const exportSummary = signal<string | null>(null);
  const crashLogs = signal<string[]>([]);
  const updateState = signal<"idle" | "checking" | "upToDate" | "available" | "failed">("idle");
  const updateInfo = signal<AppUpdate | null>(null);
  const updateError = signal<string | null>(null);
  const downloading = signal(false);
  const downloadProgress = signal(0);
  const downloadAbort = signal<AbortController | null>(null);
  const containerSession = signal("");
  const containerId = signal("");
  const systemFonts = signal<string[]>([]);
  const fontsLoaded = signal(false);

  const DEFAULT_TERMINAL_TEMPLATE = "wt.exe -w 0 new-tab -- {command}";

  const s = () => settings();
  const templateDraft = linkedSignal(() => s()?.terminalProfile.template ?? "");
  const debugLogging = linkedSignal(() =>
    section() === "diagnostics" ? backend.debugLoggingEnabled() : false,
  );
  const includeProbes = linkedSignal(() =>
    section() === "diagnostics" ? backend.includeBackgroundProbes() : true,
  );

  const autostartSupported = () => hostStatus()?.autostartSupported ?? true;
  const autostartStatus = () => hostStatus()?.autostartStatus ?? "notRegistered";
  const wslDistros = () => wsl()?.distros ?? [];

  // Scan crash logs when entering Diagnostics.
  effect(() => {
    if (section() !== "diagnostics") return;
    const acknowledged = s()?.acknowledgedCrashLogs ?? [];
    void backend
      .scanCrashLogs()
      .then((list) => crashLogs.set(list.filter((name) => !acknowledged.includes(name))))
      .catch(() => {
        // Crash log scan is best-effort.
      });
  });

  // Initialize config distro selection when entering Configuration.
  effect(() => {
    if (section() !== "configuration") return;
    if (cfgDistro()) return;
    const first = wslDistros()[0];
    if (first) untracked(() => cfgDistro.set(first.name));
  });

  // Load installed system fonts once for the font selector.
  effect(() => {
    let disposed = false;
    void backend
      .listSystemFonts()
      .then((list) => {
        if (!disposed) {
          untracked(() => {
            systemFonts.set(list);
            fontsLoaded.set(true);
          });
        }
      })
      .catch(() => {
        if (!disposed) untracked(() => fontsLoaded.set(true));
      });
    return () => {
      disposed = true;
    };
  });

  const fontItems = () => {
    const items: { value: string; title: string }[] = [
      { value: "", title: t("settings.font_default") },
    ];
    const seen = new Set<string>();
    const current = s()?.uiFontFamily?.trim() ?? "";
    if (current) {
      items.push({ value: current, title: current });
      seen.add(current.toLowerCase());
    }
    for (const family of systemFonts()) {
      if (seen.has(family.toLowerCase())) continue;
      seen.add(family.toLowerCase());
      items.push({ value: family, title: family });
    }
    return items;
  };

  const pickInstallLocation = async () => {
    const dir = await FileDialog.openFolder({
      title: t("settings.install_location_label"),
      directory: s()?.defaultInstallLocation ?? null,
    });
    if (dir) {
      try {
        await patchSettings({ defaultInstallLocation: dir });
        toastSuccess(t("common.save"));
      } catch (err) {
        toastError(t("common.error"), err);
      }
    }
  };

  const pickExportPath = async () => {
    const path = await FileDialog.saveFile({
      title: t("settings.diag_export_title"),
      fileName: `wsldesktop-diagnostics-${Date.now()}.zip`,
      filters: [{ name: "ZIP", extensions: ["zip"] }],
    });
    if (path) exportPath.set(path);
  };

  const runExport = async () => {
    if (!exportPath().trim()) return;
    exporting.set(true);
    exportSummary.set(null);
    try {
      const res = await backend.exportDiagnostics(exportPath().trim(), exportAnonymize(), appInfo().version ?? "");
      exportSummary.set(`${res.path} (${formatBytes(res.bytes)}, ${res.entries})`);
      toastSuccess(t("common.done"));
    } catch (err) {
      toastError(t("common.error"), err);
    } finally {
      exporting.set(false);
    }
  };

  const openLogsFolder = async () => {
    const dir = hostStatus()?.dataDir;
    if (!dir) return;
    try {
      backend.openDirectory(`${dir}\\logs`);
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const acknowledgeCrash = async (name: string) => {
    try {
      await backend.acknowledgeCrash(name);
      crashLogs.set(crashLogs().filter((c) => c !== name));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const toggleAutostart = async (enabled: boolean) => {
    try {
      const status = await backend.setAutostart(enabled);
      hostStatus.set(status);
      toastSuccess(enabled ? t("common.enabled") : t("common.disabled"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const checkUpdates = async () => {
    updateState.set("checking");
    updateError.set(null);
    updateInfo.set(null);
    try {
      const beta = s()?.includePrerelease ? "beta" : null;
      const update = await Updater.checkForUpdate({ channel: beta });
      await patchSettings({ lastUpdateCheckAt: Date.now() });
      if (!update || update.version === s()?.skippedVersion) {
        updateState.set("upToDate");
      } else {
        updateInfo.set(update);
        updateState.set("available");
      }
    } catch (err) {
      updateState.set("failed");
      updateError.set(formatError(err));
    }
  };

  const downloadAndInstall = async () => {
    const info = updateInfo();
    if (!info) return;
    if (!info.canInstall) {
      void openUrl(info.url || GITHUB_RELEASES_URL);
      return;
    }
    downloading.set(true);
    downloadProgress.set(0);
    const ctrl = new AbortController();
    downloadAbort.set(ctrl);
    try {
      await Updater.downloadUpdate(
        (p) => {
          if (p.total && p.total > 0) downloadProgress.set((p.received / p.total) * 100);
        },
        { signal: ctrl.signal },
      );
      await Updater.installAndRestart();
    } catch (err) {
      if (!(err instanceof Error && err.name === "AbortError")) {
        toastError(t("common.error"), err);
      }
    } finally {
      downloading.set(false);
      downloadAbort.set(null);
    }
  };

  const installOnQuit = async () => {
    try {
      await Updater.installOnQuit();
      toastInfo(t("settings.update_install_quit"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const skipVersion = async () => {
    const info = updateInfo();
    if (!info) return;
    try {
      await patchSettings({ skippedVersion: info.version });
      updateInfo.set(null);
      updateState.set("idle");
      toastInfo(t("settings.update_skip"));
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  // Auto-check for updates once per entry when enabled and the last check is stale.
  let autoUpdateChecked = false;
  effect(() => {
    if (section() !== "updates") {
      untracked(() => {
        autoUpdateChecked = false;
      });
      return;
    }
    if (autoUpdateChecked) return;
    const cur = s();
    if (!cur || !cur.updateCheckEnabled) return;
    const stale =
      !cur.lastUpdateCheckAt || Date.now() - cur.lastUpdateCheckAt > 24 * 60 * 60 * 1000;
    autoUpdateChecked = true;
    if (stale) void checkUpdates();
  });

  const sections: { key: SettingsSection; label: string }[] = [
    { key: "general", label: t("settings.tab_general") },
    { key: "desktop", label: t("settings.tab_desktop") },
    { key: "configuration", label: t("settings.tab_configuration") },
    { key: "diagnostics", label: t("settings.tab_diagnostics") },
    { key: "updates", label: t("settings.tab_updates") },
    { key: "about", label: t("settings.tab_about") },
  ];

  const templateError = () => {
    const p = s()?.terminalProfile;
    if (p?.kind !== "custom") return null;
    return validateTerminalTemplate(templateDraft());
  };

  const addAutoContainer = async () => {
    const cur = s();
    if (!cur) return;
    if (!containerSession().trim() || !containerId().trim()) return;
    const next = [
      ...cur.autostartWslcContainers,
      { session: containerSession().trim(), id: containerId().trim() },
    ];
    try {
      await patchSettings({ autostartWslcContainers: next });
      containerId.set("");
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const removeAutoContainer = async (idx: number) => {
    const cur = s();
    if (!cur) return;
    const next = cur.autostartWslcContainers.filter((_, i) => i !== idx);
    try {
      await patchSettings({ autostartWslcContainers: next });
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const toggleAutoDistro = async (name: string, checked: boolean) => {
    const cur = s();
    if (!cur) return;
    const next = checked
      ? [...new Set([...cur.autostartWslDistros, name])]
      : cur.autostartWslDistros.filter((n) => n !== name);
    try {
      await patchSettings({ autostartWslDistros: next });
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const setTerminalKind = async (kind: string) => {
    const cur = s();
    if (!cur) return;
    const needsDefaultTemplate =
      kind === "custom" &&
      validateTerminalTemplate(cur.terminalProfile.template ?? "") !== null;
    const template = needsDefaultTemplate
      ? DEFAULT_TERMINAL_TEMPLATE
      : cur.terminalProfile.template;
    try {
      await patchSettings({
        terminalProfile: {
          ...cur.terminalProfile,
          kind,
          template,
        },
      });
      if (needsDefaultTemplate) templateDraft.set(DEFAULT_TERMINAL_TEMPLATE);
      else if (kind === "custom") templateDraft.set(template ?? "");
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  const commitTerminalTemplate = async () => {
    const template = templateDraft();
    if (validateTerminalTemplate(template) !== null) return;
    const cur = s();
    if (!cur || cur.terminalProfile.template === template) return;
    try {
      await patchSettings({
        terminalProfile: {
          ...cur.terminalProfile,
          template,
        },
      });
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };

  return (
    <View class="flex-1 min-h-0 flex-row">
      {/* Vertical section list */}
      <Scroll class="w-[200px] shrink-0 border-r border-border bg-surface-sunken" contentClass="p-3 gap-1">
        <Each of={sections} key={(sec) => sec.key}>
          {(sec) => (
            <View
              class={`hover:bg-accent flex-row items-center gap-2 rounded-md px-3 h-8 ${section() === sec().key ? "bg-accent" : ""
                }`}
              role="button"
              accessibilityLabel={sec().label}
              accessibilityState={{ selected: section() === sec().key }}
              onPress={() => guardAction(() => section.set(sec().key))}
            >
              <Text
                class={`text-sm truncate ${section() === sec().key
                  ? "font-semibold text-foreground"
                  : "text-muted-foreground"
                  }`}
              >
                {sec().label}
              </Text>
            </View>
          )}
        </Each>
      </Scroll>

      {/* Content */}
      <View class="flex-1 min-w-0 min-h-0">
        <Scroll class="flex-1 min-h-0" contentClass="p-6 gap-5">
          <PageHeader title={t("settings.title")} description={t("settings.description")} />

          {/* General */}
          <If when={section() === "general"}>
            <View class="gap-5">
              <PageSection title={t("settings.tab_general")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-1">
                  <SettingsRow
                    label={t("settings.theme_label")}
                    description={t("settings.theme_desc")}
                    control={
                      <Select
                        size="sm"
                        items={[
                          { value: "system", title: t("settings.theme_system") },
                          { value: "light", title: t("settings.theme_light") },
                          { value: "dark", title: t("settings.theme_dark") },
                        ]}
                        value={s()?.themePreference ?? "system"}
                        accessibilityLabel={t("settings.theme_label")}
                        onChange={({ value }) => {
                          if (value) void patchSettings({ themePreference: value });
                        }}
                      />
                    }
                  />
                  <SettingsRow
                    label={t("settings.locale_label")}
                    description={t("settings.locale_desc")}
                    control={
                      <Select
                        size="sm"
                        items={[
                          { value: "system", title: t("settings.theme_system") },
                          { value: "zh-CN", title: "简体中文" },
                          { value: "en", title: "English" },
                        ]}
                        value={s()?.localePreference ?? "system"}
                        accessibilityLabel={t("settings.locale_label")}
                        onChange={({ value }) => {
                          if (value) void patchSettings({ localePreference: value });
                        }}
                      />
                    }
                  />
                  <SettingsRow
                    label={t("settings.font_label")}
                    description={t("settings.font_desc")}
                    control={
                      <View class="w-64">
                        <Select
                          size="sm"
                          searchable
                          cleanable
                          searchPlaceholder={t("settings.font_search")}
                          items={fontItems()}
                          value={s()?.uiFontFamily ?? ""}
                          disabled={!fontsLoaded()}
                          accessibilityLabel={t("settings.font_label")}
                          triggerTestID="settings-font-select"
                          onChange={({ value }) => {
                            const next = (value ?? "").trim();
                            void patchSettings({ uiFontFamily: next ? next : null });
                          }}
                        />
                      </View>
                    }
                  />
                </View>
              </PageSection>

              <PageSection title={t("settings.terminal_profile_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <Text class="text-xs text-muted-foreground">{t("settings.terminal_profile_desc")}</Text>
                  <Select
                    size="sm"
                    items={[
                      { value: "integrated", title: t("settings.terminal_integrated") },
                      { value: "wtReuse", title: t("settings.terminal_wt_reuse") },
                      { value: "wtNew", title: t("settings.terminal_wt_new") },
                      { value: "conhost", title: t("settings.terminal_conhost") },
                      { value: "custom", title: t("settings.terminal_custom") },
                    ]}
                    value={s()?.terminalProfile.kind ?? "integrated"}
                    accessibilityLabel={t("settings.terminal_profile_label")}
                    onChange={({ value }) => {
                      if (value) void setTerminalKind(value);
                    }}
                  />
                  <If when={s()?.terminalProfile.kind === "custom"}>
                    <FormField
                      label={t("settings.terminal_template_label")}
                      description={t("settings.terminal_template_hint")}
                      error={templateError()}
                    >
                      <Input
                        size="sm"
                        value={templateDraft()}
                        placeholder={DEFAULT_TERMINAL_TEMPLATE}
                        accessibilityLabel={t("settings.terminal_template_label")}
                        onChange={({ value }) => templateDraft.set(value)}
                        onBlur={() => void commitTerminalTemplate()}
                      />
                    </FormField>
                  </If>
                </View>
              </PageSection>

              <PageSection title={t("settings.install_location_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <Text class="text-xs text-muted-foreground">{t("settings.install_location_desc")}</Text>
                  <View class="flex-row gap-2">
                    <View class="flex-1">
                      <Input
                        size="sm"
                        value={s()?.defaultInstallLocation ?? ""}
                        placeholder="C:\\WSL"
                        accessibilityLabel={t("settings.install_location_label")}
                        onChange={({ value }) => {
                          void patchSettings({ defaultInstallLocation: value.trim() || null });
                        }}
                      />
                    </View>
                    <Button variant="outline" size="sm" onPress={() => void pickInstallLocation()}>
                      <Text>{t("common.browse")}</Text>
                    </Button>
                  </View>
                </View>
              </PageSection>

              <PageSection title={t("settings.mirror_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <Text class="text-xs text-muted-foreground">{t("settings.mirror_desc")}</Text>
                  <View class="flex-row gap-2">
                    <View class="flex-1">
                      <Input
                        size="sm"
                        value={s()?.defaultImageRegistry ?? ""}
                        placeholder="registry.example.com"
                        accessibilityLabel={t("settings.mirror_label")}
                        onChange={({ value }) => {
                          void patchSettings({ defaultImageRegistry: value.trim() || null });
                        }}
                      />
                    </View>
                    <Button
                      variant="outline"
                      size="sm"
                      onPress={() => {
                        void patchSettings({ defaultImageRegistry: null });
                      }}
                    >
                      <Text>{t("common.reset")}</Text>
                    </Button>
                  </View>
                </View>
              </PageSection>

              <PageSection title={t("settings.hide_wslc_label")}>
                <View class="rounded-xl border border-border bg-card p-4">
                  <SettingsRow
                    label={t("settings.hide_wslc_label")}
                    description={t("settings.hide_wslc_desc")}
                    control={
                      <Switch
                        checked={s()?.hideWslcNav ?? false}
                        accessibilityLabel={t("settings.hide_wslc_label")}
                        onChange={({ checked }) => {
                          void patchSettings({ hideWslcNav: checked });
                        }}
                      />
                    }
                  />
                </View>
              </PageSection>
            </View>
          </If>

          {/* Desktop & Startup */}
          <If when={section() === "desktop"}>
            <View class="gap-5">
              <PageSection title={t("settings.close_action_label")}>
                <View class="rounded-xl border border-border bg-card p-4">
                  <RadioGroup
                    value={s()?.closeAction ?? "ask"}
                    accessibilityLabel={t("settings.close_action_label")}
                    onChange={({ value }) => {
                      void patchSettings({ closeAction: value });
                    }}
                  >
                    <RadioGroupItem value="ask">{t("settings.close_action_ask")}</RadioGroupItem>
                    <RadioGroupItem value="minimizeToTray">{t("settings.close_action_tray")}</RadioGroupItem>
                    <RadioGroupItem value="quit">{t("settings.close_action_quit")}</RadioGroupItem>
                  </RadioGroup>
                </View>
              </PageSection>

              <PageSection title={t("settings.autostart_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-1">
                  <SettingsRow
                    label={t("settings.autostart_label")}
                    description={t("settings.autostart_desc")}
                    disabled={!autostartSupported()}
                    control={
                      <Switch
                        checked={autostartStatus() === "enabled"}
                        disabled={!autostartSupported()}
                        accessibilityLabel={t("settings.autostart_label")}
                        onChange={({ checked }) => void toggleAutostart(checked)}
                      />
                    }
                  />
                  <If when={!autostartSupported()}>
                    <Alert variant="destructive" icon="triangle-alert">
                      <AlertTitle>
                        <Text class="text-xs text-destructive">{t("settings.autostart_too_long")}</Text>
                      </AlertTitle>
                    </Alert>
                  </If>
                  <SettingsRow
                    label={t("settings.autostart_minimized_label")}
                    control={
                      <Switch
                        checked={s()?.autostartStartMinimized ?? false}
                        accessibilityLabel={t("settings.autostart_minimized_label")}
                        onChange={({ checked }) => {
                          void patchSettings({ autostartStartMinimized: checked });
                        }}
                      />
                    }
                  />
                  <SettingsRow
                    label={t("settings.autostart_delay_label")}
                    control={
                      <View class="w-24">
                        <Input
                          size="sm"
                          value={String(s()?.autostartDelaySecs ?? 5)}
                          accessibilityLabel={t("settings.autostart_delay_label")}
                          onChange={({ value }) => {
                            if (value.trim() === "") return;
                            const n = Number(value);
                            if (Number.isFinite(n) && n >= 0) {
                              void patchSettings({ autostartDelaySecs: Math.min(120, Math.round(n)) }).catch(
                                (err) => toastError(t("common.error"), err),
                              );
                            }
                          }}
                        />
                      </View>
                    }
                  />
                  <SettingsRow
                    label={t("settings.autostart_wslc_session_label")}
                    control={
                      <Switch
                        checked={s()?.autostartWslcDefaultSession ?? false}
                        accessibilityLabel={t("settings.autostart_wslc_session_label")}
                        onChange={({ checked }) => {
                          void patchSettings({ autostartWslcDefaultSession: checked });
                        }}
                      />
                    }
                  />
                  <SettingsRow
                    label={t("settings.suppress_keepalive_label")}
                    control={
                      <Switch
                        checked={s()?.suppressKeepaliveExitPrompt ?? false}
                        accessibilityLabel={t("settings.suppress_keepalive_label")}
                        onChange={({ checked }) => {
                          void patchSettings({ suppressKeepaliveExitPrompt: checked });
                        }}
                      />
                    }
                  />
                </View>
              </PageSection>

              <PageSection title={t("settings.autostart_distros_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-2">
                  <If
                    when={wslDistros().length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("wsl.empty_title")}</Text>}
                  >
                    <Each of={wslDistros()} key={(d) => d.name}>
                      {(d) => (
                        <Checkbox
                          checked={(s()?.autostartWslDistros ?? []).includes(d().name)}
                          accessibilityLabel={d().name}
                          onChange={({ checked }) => void toggleAutoDistro(d().name, checked)}
                        >
                          <Text class="text-sm text-foreground">{d().name}</Text>
                        </Checkbox>
                      )}
                    </Each>
                  </If>
                </View>
              </PageSection>

              <PageSection title={t("settings.autostart_containers_label")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <View class="flex-row gap-2">
                    <View class="flex-1">
                      <Input
                        size="sm"
                        value={containerSession()}
                        placeholder={t("settings.autostart_container_session")}
                        accessibilityLabel={t("settings.autostart_container_session")}
                        onChange={({ value }) => containerSession.set(value)}
                      />
                    </View>
                    <View class="flex-1">
                      <Input
                        size="sm"
                        value={containerId()}
                        placeholder={t("settings.autostart_container_id")}
                        accessibilityLabel={t("settings.autostart_container_id")}
                        onChange={({ value }) => containerId.set(value)}
                      />
                    </View>
                    <Button variant="outline" size="sm" onPress={() => void addAutoContainer()}>
                      <Text>{t("common.add")}</Text>
                    </Button>
                  </View>
                  <If
                    when={(s()?.autostartWslcContainers ?? []).length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("overview.active_containers_empty")}</Text>}
                  >
                    <View class="gap-1">
                      <Each of={s()?.autostartWslcContainers ?? []} key="index">
                        {(c, idx) => (
                          <View class="flex-row items-center justify-between gap-2 rounded-md border border-border-subtle px-2 py-1">
                            <Text class="text-xs font-mono text-foreground">
                              {c().session} / {c().id}
                            </Text>
                            <Button variant="ghost" size="xs" iconOnly accessibilityLabel={t("common.remove")} onPress={() => void removeAutoContainer(idx())}>
                              <AppIcon name="x" size={12} />
                            </Button>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              </PageSection>
            </View>
          </If>

          {/* Configuration */}
          <If when={section() === "configuration"}>
            <View class="gap-3">
              <View class="flex-row items-center gap-2">
                <View class="w-56">
                  <Select
                    size="sm"
                    items={[
                      { value: "wslconfig", title: t("config.target_wslconfig") },
                      { value: "wslConf", title: t("config.target_wsl_conf") },
                      { value: "wslcSettings", title: t("config.target_wslc_settings") },
                    ]}
                    value={cfgTarget()}
                    accessibilityLabel={t("common.path")}
                    onChange={({ value }) => {
                      if (value) guardAction(() => cfgTarget.set(value as ConfigTargetKind));
                    }}
                  />
                </View>
                <If when={cfgTarget() === "wslConf"}>
                  <View class="w-48">
                    <Select
                      size="sm"
                      items={wslDistros().map((d) => ({ value: d.name, title: d.name }))}
                      value={cfgDistro() || null}
                      accessibilityLabel={t("config.select_distro")}
                      onChange={({ value }) => {
                        if (value) guardAction(() => cfgDistro.set(value));
                      }}
                    />
                  </View>
                </If>
              </View>
              <If when={cfgTarget() !== "wslConf" || !!cfgDistro()}>
                <ConfigEditor
                  target={cfgTarget()}
                  distroName={cfgTarget() === "wslConf" ? cfgDistro() : undefined}
                />
              </If>
              <If when={cfgTarget() === "wslConf" && !cfgDistro()}>
                <EmptyState icon="boxes" title={t("wsl.empty_title")} />
              </If>
            </View>
          </If>

          {/* Diagnostics */}
          <If when={section() === "diagnostics"}>
            <View class="gap-5">
              <PageSection title={t("settings.tab_diagnostics")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-1">
                  <SettingsRow
                    label={t("settings.diag_debug_label")}
                    control={
                      <Switch
                        checked={debugLogging()}
                        accessibilityLabel={t("settings.diag_debug_label")}
                        onChange={({ checked }) => {
                          debugLogging.set(checked);
                          void backend.setDebugLogging(checked).catch((err) => {
                            debugLogging.set(!checked);
                            toastError(t("common.error"), err);
                          });
                        }}
                      />
                    }
                  />
                  <SettingsRow
                    label={t("settings.diag_probes_label")}
                    control={
                      <Switch
                        checked={includeProbes()}
                        accessibilityLabel={t("settings.diag_probes_label")}
                        onChange={({ checked }) => {
                          includeProbes.set(checked);
                          void backend.setIncludeBackgroundProbes(checked).catch((err) => {
                            includeProbes.set(!checked);
                            toastError(t("common.error"), err);
                          });
                        }}
                      />
                    }
                  />
                  <View class="flex-row items-center justify-between gap-2 pt-2">
                    <Text class="text-xs text-muted-foreground">{t("settings.diag_log_dir")}</Text>
                    <View selectable>
                      <Text class="text-xs font-mono text-foreground">
                        {`${hostStatus()?.dataDir ?? "—"}\\logs`}
                      </Text>
                    </View>
                  </View>
                  <View class="flex-row items-center gap-2 pt-2">
                    <Button variant="default" size="sm" onPress={() => diagDialog.set(true)}>
                      <Text>{t("settings.diag_export_title")}</Text>
                    </Button>
                    <Button variant="outline" size="sm" onPress={() => void openLogsFolder()}>
                      <Text>{t("settings.diag_open_logs")}</Text>
                    </Button>
                  </View>
                </View>
              </PageSection>

              <PageSection title={t("settings.diag_crash_logs")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-2">
                  <If
                    when={crashLogs().length > 0}
                    else={<Text class="text-xs text-muted-foreground">{t("settings.diag_no_crashes")}</Text>}
                  >
                    <Each of={crashLogs()} key="index">
                      {(name) => (
                        <View class="flex-row items-center justify-between gap-2 py-1">
                          <Text class="text-xs font-mono text-foreground truncate">{name()}</Text>
                          <Button variant="ghost" size="xs" onPress={() => void acknowledgeCrash(name())}>
                            <Text>{t("settings.diag_mark_read")}</Text>
                          </Button>
                        </View>
                      )}
                    </Each>
                  </If>
                </View>
              </PageSection>
            </View>
          </If>

          {/* Updates */}
          <If when={section() === "updates"}>
            <View class="gap-5">
              <PageSection title={t("settings.tab_updates")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <KeyValueList
                    items={[
                      {
                        label: t("settings.update_current"),
                        value: appInfo().version ?? hostStatus()?.version ?? "—",
                      },
                      {
                        label: t("settings.update_last_checked"),
                        value: s()?.lastUpdateCheckAt
                          ? formatTime(s()?.lastUpdateCheckAt ?? null)
                          : t("settings.update_never_checked"),
                      },
                      {
                        label: t("common.status"),
                        value:
                          updateState() === "checking"
                            ? t("settings.update_checking")
                            : updateState() === "upToDate"
                              ? t("settings.update_up_to_date")
                              : updateState() === "available"
                                ? t("settings.update_available", { version: updateInfo()?.version ?? "" })
                                : updateState() === "failed"
                                  ? t("settings.update_failed")
                                  : t("settings.update_idle"),
                      },
                    ]}
                  />
                  <View class="flex-row items-center gap-2 flex-wrap">
                    <Button variant="default" size="sm" loading={updateState() === "checking"} onPress={() => void checkUpdates()}>
                      <Text>{t("settings.update_check")}</Text>
                    </Button>
                    <Button variant="outline" size="sm" onPress={() => void openUrl(GITHUB_RELEASES_URL)}>
                      <Text>{t("settings.update_open_release")}</Text>
                    </Button>
                  </View>
                  <If when={updateError()}>
                    <Text class="text-xs text-destructive">{updateError() ?? ""}</Text>
                  </If>
                  <If when={updateInfo()}>
                    <View class="gap-2 rounded-lg border border-border-subtle p-3">
                      <View class="flex-row items-center justify-between">
                        <Text class="text-sm font-medium text-foreground">
                          {t("settings.update_available", { version: updateInfo()?.version ?? "" })}
                        </Text>
                        <If when={updateInfo()?.canInstall}>
                          <Badge variant="info">{t("settings.update_install_badge")}</Badge>
                        </If>
                      </View>
                      <If when={updateInfo()?.notes}>
                        <Text class="text-xs text-muted-foreground">{updateInfo()?.notes ?? ""}</Text>
                      </If>
                      <If when={downloading()}>
                        <Progress value={downloadProgress()} trackClass="h-1.5 bg-muted" indicatorClass="bg-primary" />
                      </If>
                      <View class="flex-row items-center gap-2 flex-wrap">
                        <Button variant="default" size="sm" loading={downloading()} onPress={() => void downloadAndInstall()}>
                          <Text>{t("settings.update_install")}</Text>
                        </Button>
                        <Button variant="outline" size="sm" onPress={() => void installOnQuit()}>
                          <Text>{t("settings.update_install_quit")}</Text>
                        </Button>
                        <Button variant="ghost" size="sm" onPress={() => void skipVersion()}>
                          <Text>{t("settings.update_skip")}</Text>
                        </Button>
                      </View>
                    </View>
                  </If>
                  <View class="flex-row items-center justify-between">
                    <View class="gap-0.5">
                      <Text class="text-sm text-foreground">{t("settings.update_auto_label")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.update_auto_desc")}</Text>
                    </View>
                    <Switch
                      checked={s()?.updateCheckEnabled ?? true}
                      accessibilityLabel={t("settings.update_auto_label")}
                      onChange={({ checked }) => {
                        void patchSettings({ updateCheckEnabled: checked }).catch((err) =>
                          toastError(t("common.error"), err),
                        );
                      }}
                    />
                  </View>
                  <View class="flex-row items-center justify-between">
                    <View class="gap-0.5">
                      <Text class="text-sm text-foreground">{t("settings.update_prerelease")}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.update_prerelease_disabled")}</Text>
                    </View>
                    <Switch
                      checked={s()?.includePrerelease ?? false}
                      disabled
                      accessibilityLabel={t("settings.update_prerelease")}
                    />
                  </View>
                </View>
              </PageSection>
            </View>
          </If>

          {/* About */}
          <If when={section() === "about"}>
            <View class="gap-5">
              <PageSection title={t("settings.tab_about")}>
                <View class="rounded-xl border border-border bg-card p-4 gap-3">
                  <View class="flex-row items-center gap-3 pb-1">
                    <AppLogo size={40} label={APP_NAME} />
                    <View class="gap-0.5">
                      <Text class="text-base font-semibold text-foreground">{APP_NAME}</Text>
                      <Text class="text-xs text-muted-foreground">{t("settings.about_tagline")}</Text>
                    </View>
                  </View>
                  <KeyValueList
                    items={[
                      { label: t("common.app_name"), value: APP_NAME },
                      {
                        label: t("common.version"),
                        value: appInfo().version ?? hostStatus()?.version ?? "—",
                      },
                      {
                        label: t("settings.about_runtime"),
                        value: `NSH ${Updater.shellInfo().nshVersion}`,
                      },
                      { label: t("settings.about_mode"), value: hostStatus()?.runMode ?? "standard" },
                      { label: t("settings.about_data_dir"), value: hostStatus()?.dataDir ?? "—", mono: true },
                      { label: t("settings.about_license"), value: "MIT" },
                    ]}
                  />
                  <View class="flex-row items-center gap-2 flex-wrap">
                    <Button
                      variant="outline"
                      size="sm"
                      onPress={() => {
                        const dir = hostStatus()?.dataDir;
                        if (dir) {
                          try {
                            backend.openDirectory(dir);
                          } catch (err) {
                            toastError(t("common.error"), err);
                          }
                        }
                      }}
                    >
                      <Text>{t("common.open_folder")}</Text>
                    </Button>
                    <Button variant="outline" size="sm" onPress={() => void openUrl(GITHUB_REPO_URL)}>
                      <View class="flex-row items-center gap-1.5">
                        <AppIcon name="externalLink" size={14} />
                        <Text>{t("settings.about_repo")}</Text>
                      </View>
                    </Button>
                  </View>
                </View>
              </PageSection>
            </View>
          </If>
        </Scroll>
      </View>

      {/* Diagnostics export dialog */}
      <Dialog open={diagDialog()} onOpenChange={({ open }) => diagDialog.set(open)}>
        <DialogContent class="w-[520px]">
          <DialogHeader>
            <DialogTitle>
              <Text class="text-base font-semibold text-foreground">{t("settings.diag_export_title")}</Text>
            </DialogTitle>
            <DialogDescription>
              <Text class="text-xs text-muted-foreground">{t("settings.diag_export_desc")}</Text>
            </DialogDescription>
          </DialogHeader>
          <DialogBody>
            <Checkbox
              checked={exportAnonymize()}
              accessibilityLabel={t("settings.diag_anonymize")}
              onChange={({ checked }) => exportAnonymize.set(checked)}
            >
              <Text class="text-sm text-foreground">{t("settings.diag_anonymize")}</Text>
            </Checkbox>
            <FormField label={t("settings.diag_export_path")} required>
              <View class="flex-row gap-2">
                <View class="flex-1">
                  <Input
                    size="sm"
                    value={exportPath()}
                    accessibilityLabel={t("settings.diag_export_title")}
                    onChange={({ value }) => exportPath.set(value)}
                  />
                </View>
                <Button variant="outline" size="sm" onPress={() => void pickExportPath()}>
                  <Text>{t("common.browse")}</Text>
                </Button>
              </View>
            </FormField>
            <If when={exportSummary()}>
              <Text class="text-xs text-success">{exportSummary() ?? ""}</Text>
            </If>
          </DialogBody>
          <DialogFooter>
            <Button variant="outline" onPress={() => diagDialog.set(false)}>
              <Text>{t("common.close")}</Text>
            </Button>
            <Button
              variant="default"
              loading={exporting()}
              disabled={!exportPath().trim()}
              onPress={() => void runExport()}
            >
              <Text>{t("common.export")}</Text>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}
