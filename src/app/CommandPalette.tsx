// Command palette (Ctrl+K) built on nsh-ui CommandDialog + Command.
import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Command, CommandDialog, Kbd, toast } from "nsh-ui";
import type { CommandItem } from "nsh-ui";
import { backend, patchSettings, refreshAll, wsl, wslcResources } from "../store/appStore";
import {
  commandPaletteOpen,
  focusContainer,
  navigate,
  toggleTerminalDock,
  type Route,
  type WslcTab,
} from "./navigation";
import { formatError } from "../lib/errors";
import { toastInfo } from "../ui/Toast";

/** Props for {@link CommandPalette}. */
export interface CommandPaletteProps {
  onOpenInstall: () => void;
  onOpenRunContainer: () => void;
  onOpenPullImage: () => void;
  onOpenExportDiagnostics: () => void;
  onOpenUpdateCheck: () => void;
}

interface PaletteAction {
  id: string;
  label: string;
  group: string;
  keywords: string[];
  shortcut?: string;
  run: () => unknown;
}

/** Global command palette. */
export function CommandPalette(props: CommandPaletteProps) {
  const actions = (): PaletteAction[] => {
    const items: PaletteAction[] = [];
    const nav = (id: string, label: string, r: Route, keywords: string[] = [], shortcut?: string) => {
      items.push({
        id,
        label,
        group: t("shell.command_group_navigation"),
        keywords,
        shortcut,
        run: () => navigate(r),
      });
    };
    nav("nav-overview", t("shell.nav_overview"), { page: "overview" }, ["home", "dashboard", "概览"], "mod+1");
    nav("nav-distros", t("shell.nav_distros"), { page: "distros" }, ["wsl", "linux", "发行版"], "mod+2");
    const wslcTabs: WslcTab[] = ["containers", "images", "volumes", "networks", "registries"];
    wslcTabs.forEach((tab) => {
      const labelKey =
        tab === "containers"
          ? "shell.nav_wslc_containers"
          : tab === "images"
            ? "shell.nav_wslc_images"
            : tab === "volumes"
              ? "shell.nav_wslc_volumes"
              : tab === "networks"
                ? "shell.nav_wslc_networks"
                : "shell.nav_wslc_registries";
      nav(`nav-wslc-${tab}`, t(labelKey), { page: "wslc", tab }, ["wslc", "container", tab], tab === "containers" ? "mod+3" : undefined);
    });
    nav("nav-tasks", t("shell.nav_tasks"), { page: "tasks" }, ["jobs", "log", "任务"], "mod+4");
    nav("nav-settings", t("shell.nav_settings"), { page: "settings" }, ["preferences", "设置"], "mod+,");

    const act = (id: string, label: string, keywords: string[], run: () => unknown, shortcut?: string) => {
      items.push({ id, label, group: t("shell.command_group_actions"), keywords, shortcut, run });
    };
    act("act-refresh", t("shell.command_refresh_all"), ["reload", "刷新"], async () => {
      await refreshAll();
    }, "f5");
    act("act-theme-system", t("shell.command_theme_system"), ["theme", "外观"], () => patchSettings({ themePreference: "system" }));
    act("act-theme-light", t("shell.command_theme_light"), ["theme", "light", "浅色"], () => patchSettings({ themePreference: "light" }));
    act("act-theme-dark", t("shell.command_theme_dark"), ["theme", "dark", "深色"], () => patchSettings({ themePreference: "dark" }));
    act("act-locale-system", t("shell.command_locale_system"), ["language", "语言"], () => patchSettings({ localePreference: "system" }));
    act("act-locale-en", t("shell.command_locale_en"), ["language", "english"], () => patchSettings({ localePreference: "en" }));
    act("act-locale-zh", t("shell.command_locale_zh"), ["language", "chinese", "中文"], () => patchSettings({ localePreference: "zh-CN" }));
    act("act-terminal", t("shell.command_open_terminal"), ["shell", "终端"], () => toggleTerminalDock(), "mod+j");
    act("act-shutdown-wsl", t("shell.command_shutdown_wsl"), ["stop", "wsl", "关闭"], () => {
      backend.wslAction({ kind: "shutdown" });
      toastInfo(t("wsl.action_submitted"));
    });
    act("act-start-session", t("shell.command_start_wslc_session"), ["wslc", "container"], () => {
      backend.wslcAction({ kind: "sessionStart" });
      toastInfo(t("wsl.action_submitted"));
    });
    act("act-install", t("shell.command_install_distro"), ["import", "wsl"], () => props.onOpenInstall());
    act("act-run-container", t("shell.command_run_container"), ["wslc", "docker"], () => props.onOpenRunContainer());
    act("act-pull-image", t("shell.command_pull_image"), ["wslc", "docker", "image"], () => props.onOpenPullImage());
    act("act-export-diag", t("shell.command_export_diagnostics"), ["diagnostics", "zip", "诊断"], () => props.onOpenExportDiagnostics());
    act("act-check-updates", t("shell.command_check_updates"), ["update", "version", "更新"], () => props.onOpenUpdateCheck());

    for (const distro of wsl()?.distros ?? []) {
      items.push({
        id: `distro-${distro.name}`,
        label: distro.name,
        group: t("shell.command_group_distros"),
        keywords: [distro.name.toLowerCase(), "wsl", "distro"],
        run: () => navigate({ page: "distro", name: distro.name }),
      });
    }
    for (const container of (wslcResources() ?? []).filter((r) => r.kind === "container")) {
      const label = container.name || container.id;
      items.push({
        id: `container-${container.session}-${container.id}`,
        label,
        group: t("shell.command_group_containers"),
        keywords: [label.toLowerCase(), container.id.toLowerCase(), "wslc", "container"],
        run: () => {
          focusContainer.set({ session: container.session, id: container.id });
          navigate({ page: "wslc", tab: "containers" });
        },
      });
    }
    return items;
  };

  const commandItems = (): CommandItem[] =>
    actions().map((a) => ({
      id: a.id,
      label: a.label,
      group: a.group,
      keywords: a.keywords,
      shortcut: a.shortcut ?? null,
      disabled: false,
    }));

  const handleSelect = ({ id }: { id: string }) => {
    const action = actions().find((a) => a.id === id);
    if (!action) return;
    commandPaletteOpen.set(false);
    try {
      const result = action.run();
      void Promise.resolve(result).catch((err) => {
        toast(t("common.error"), { kind: "error", description: formatError(err), duration: 6000 });
      });
    } catch (err) {
      toast(t("common.error"), { kind: "error", description: formatError(err), duration: 6000 });
    }
  };

  return (
    <CommandDialog
      open={commandPaletteOpen()}
      onOpenChange={({ open }) => commandPaletteOpen.set(open)}
      accessibilityLabel={t("shell.command_search")}
    >
      <Command
        items={commandItems()}
        placeholder={t("shell.command_placeholder")}
        autoFocus
        empty={
          <View class="py-8 items-center">
            <Text class="text-sm text-muted-foreground">{t("shell.command_empty")}</Text>
          </View>
        }
        footer={
          <View class="flex-row items-center justify-end gap-3 px-3 py-2 border-t border-border-subtle">
            <View class="flex-row items-center gap-1">
              <Kbd>↑↓</Kbd>
              <Text class="text-[11px] text-muted-foreground">{t("shell.command_hint_navigate")}</Text>
            </View>
            <View class="flex-row items-center gap-1">
              <Kbd>Enter</Kbd>
              <Text class="text-[11px] text-muted-foreground">{t("shell.command_hint_run")}</Text>
            </View>
            <View class="flex-row items-center gap-1">
              <Kbd>Esc</Kbd>
              <Text class="text-[11px] text-muted-foreground">{t("shell.command_hint_close")}</Text>
            </View>
          </View>
        }
        onSelect={handleSelect}
      />
    </CommandDialog>
  );
}
