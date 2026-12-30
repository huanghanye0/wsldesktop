// Collapsible left navigation sidebar with workspace/system groups.
import { Scroll, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Badge, Button, ResizablePanel } from "nsh-ui";
import { AppIcon, type AppIconName } from "../ui/AppIcon";
import { activeTasks, settings, wsl, patchSettings } from "../store/appStore";
import {
  navigate,
  route,
  routeKey,
  sidebarCollapsed,
  sidebarWidth,
  type Route,
  type WslcTab,
} from "./navigation";
import {
  SIDEBAR_COLLAPSED_WIDTH,
  SIDEBAR_MAX_WIDTH,
  SIDEBAR_MIN_WIDTH,
  clampSidebarWidth,
} from "../lib/constants";

interface NavItem {
  key: string;
  labelKey:
  | "shell.nav_overview"
  | "shell.nav_distros"
  | "shell.nav_wslc"
  | "shell.nav_tasks"
  | "shell.nav_settings";
  icon: AppIconName;
  route: Route;
  badge?: () => string | null;
}

/** Navigation sidebar. */
export function Sidebar() {
  const collapsed = () => sidebarCollapsed();
  const width = () => clampSidebarWidth(sidebarWidth());
  return (
    <ResizablePanel
      preferredSize={collapsed() ? SIDEBAR_COLLAPSED_WIDTH : width()}
      minSize={collapsed() ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_MIN_WIDTH}
      maxSize={collapsed() ? SIDEBAR_COLLAPSED_WIDTH : SIDEBAR_MAX_WIDTH}
      fixed
      onResize={({ size }) => {
        if (collapsed()) return;
        const next = clampSidebarWidth(size);
        if (next === width()) return;
        sidebarWidth.set(next);
        void patchSettings({ sidebarWidth: next }).catch(() => { });
      }}
    >
      <SidebarContent />
    </ResizablePanel>
  );
}

/** Sidebar navigation content inside its resizable panel. */
function SidebarContent() {
  const collapsed = () => sidebarCollapsed();
  const hideWslc = () => settings()?.hideWslcNav ?? false;
  const runningDistros = () => {
    const list = wsl()?.distros ?? [];
    return list.filter((d) => d.state.toLowerCase() === "running").length;
  };
  const totalDistros = () => (wsl()?.distros ?? []).length;
  const activeCount = () => activeTasks().length;
  const wslcTabs: {
    tab: WslcTab;
    labelKey:
    | "shell.nav_wslc_containers"
    | "shell.nav_wslc_images"
    | "shell.nav_wslc_volumes"
    | "shell.nav_wslc_networks"
    | "shell.nav_wslc_registries";
    icon: AppIconName;
  }[] = [
      { tab: "containers", labelKey: "shell.nav_wslc_containers", icon: "container" },
      { tab: "images", labelKey: "shell.nav_wslc_images", icon: "layers" },
      { tab: "volumes", labelKey: "shell.nav_wslc_volumes", icon: "hardDrive" },
      { tab: "networks", labelKey: "shell.nav_wslc_networks", icon: "network" },
      { tab: "registries", labelKey: "shell.nav_wslc_registries", icon: "keyRound" },
    ];
  const workspaceItems: NavItem[] = [
    { key: "overview", labelKey: "shell.nav_overview", icon: "house", route: { page: "overview" } },
    {
      key: "distros",
      labelKey: "shell.nav_distros",
      icon: "boxes",
      route: { page: "distros" },
      badge: () => (totalDistros() > 0 ? `${runningDistros()}/${totalDistros()}` : null),
    },
    {
      key: "wslc",
      labelKey: "shell.nav_wslc",
      icon: "container",
      route: { page: "wslc", tab: "containers" },
    },
  ];
  const systemItems: NavItem[] = [
    {
      key: "tasks",
      labelKey: "shell.nav_tasks",
      icon: "activity",
      route: { page: "tasks" },
      badge: () => (activeCount() > 0 ? String(activeCount()) : null),
    },
    {
      key: "settings",
      labelKey: "shell.nav_settings",
      icon: "settings",
      route: { page: "settings" },
    },
  ];

  const isActive = (r: Route) => {
    const cur = route();
    if (r.page === "wslc" && cur.page === "wslc") return true;
    if (r.page === "distros" && cur.page === "distro") return true;
    return routeKey(r).split(":")[0] === routeKey(cur).split(":")[0];
  };

  const toggleCollapsed = async () => {
    const next = !collapsed();
    sidebarCollapsed.set(next);
    try {
      await patchSettings({ sidebarCollapsed: next });
    } catch {
      // Sidebar state still reflects the local toggle.
    }
  };

  return (
    <View testID="sidebar-content" class="flex-1 min-h-0 min-w-0 flex-col bg-sidebar">
      <Scroll class="flex-1 min-h-0" contentClass="gap-0">
        <View class="p-3 gap-1">
          <If when={!collapsed()}>
            <Text class="text-[11px] font-medium uppercase tracking-wide text-muted-foreground px-2 py-1">
              {t("shell.nav_workspace")}
            </Text>
          </If>
          <Each of={workspaceItems} key={(item) => item.key}>
            {(item) => (
              <View
                class={`hover:bg-sidebar-accent flex-row items-center gap-2.5 rounded-md px-2.5 h-8 ${isActive(item().route)
                  ? "bg-sidebar-accent border-l-2 border-sidebar-primary"
                  : "border-l-2 border-transparent"
                  }`}
                role="button"
                accessibilityLabel={t(item().labelKey)}
                accessibilityState={{ selected: isActive(item().route) }}
                onPress={() => navigate(item().route)}
                activeStyle={{ opacity: 0.85 }}
              >
                <AppIcon
                  name={item().icon}
                  size={16}
                  class={isActive(item().route) ? "text-sidebar-primary" : "text-sidebar-foreground"}
                />
                <If when={!collapsed()}>
                  <Text
                    class={`text-sm flex-1 truncate ${isActive(item().route)
                      ? "font-semibold text-sidebar-accent-foreground"
                      : "text-sidebar-foreground"
                      }`}
                  >
                    {t(item().labelKey)}
                  </Text>
                </If>
                <If when={!collapsed() && !!item().badge?.()}>
                  <Badge variant="secondary">{item().badge?.() ?? ""}</Badge>
                </If>
              </View>
            )}
          </Each>

          <If when={!collapsed() && !hideWslc()}>
            <View class="pl-6 gap-0.5 pt-0.5">
              <Each of={wslcTabs} key={(tab) => tab.tab}>
                {(tab) => {
                  const selected = () => {
                    const cur = route();
                    return cur.page === "wslc" && cur.tab === tab().tab;
                  };
                  return (
                    <View
                      class={`hover:bg-sidebar-accent flex-row items-center gap-2 rounded-md px-2 h-7 ${selected() ? "bg-sidebar-accent" : ""}`}
                      role="button"
                      accessibilityLabel={t(tab().labelKey)}
                      accessibilityState={{ selected: selected() }}
                      onPress={() => navigate({ page: "wslc", tab: tab().tab })}
                    >
                      <AppIcon
                        name={tab().icon}
                        size={14}
                        class={selected() ? "text-sidebar-primary" : "text-muted-foreground"}
                      />
                      <Text
                        class={`text-xs truncate ${selected() ? "font-medium text-sidebar-accent-foreground" : "text-sidebar-foreground"
                          }`}
                      >
                        {t(tab().labelKey)}
                      </Text>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>
        </View>

        <View class="p-3 gap-1 border-t border-sidebar-border">
          <If when={!collapsed()}>
            <Text class="text-[11px] font-medium uppercase tracking-wide text-muted-foreground px-2 py-1">
              {t("shell.nav_system")}
            </Text>
          </If>
          <Each of={systemItems} key={(item) => item.key}>
            {(item) => (
              <View
                class={`hover:bg-sidebar-accent flex-row items-center gap-2.5 rounded-md px-2.5 h-8 ${isActive(item().route)
                  ? "bg-sidebar-accent border-l-2 border-sidebar-primary"
                  : "border-l-2 border-transparent"
                  }`}
                role="button"
                accessibilityLabel={t(item().labelKey)}
                accessibilityState={{ selected: isActive(item().route) }}
                onPress={() => navigate(item().route)}
              >
                <AppIcon
                  name={item().icon}
                  size={16}
                  class={isActive(item().route) ? "text-sidebar-primary" : "text-sidebar-foreground"}
                />
                <If when={!collapsed()}>
                  <Text
                    class={`text-sm flex-1 truncate ${isActive(item().route)
                      ? "font-semibold text-sidebar-accent-foreground"
                      : "text-sidebar-foreground"
                      }`}
                  >
                    {t(item().labelKey)}
                  </Text>
                </If>
                <If when={!collapsed() && !!item().badge?.()}>
                  <Badge variant="info">{item().badge?.() ?? ""}</Badge>
                </If>
              </View>
            )}
          </Each>
        </View>
      </Scroll>

      <View class="p-2 border-t border-sidebar-border">
        <Button
          variant="ghost"
          size="sm"
          iconOnly={collapsed()}
          accessibilityLabel={t("shell.toggle_sidebar")}
          onPress={() => void toggleCollapsed()}
          class={collapsed() ? "" : "w-full justify-start"}
        >
          <View class="flex-row items-center gap-2">
            <AppIcon name="panelLeft" size={16} />
            <If when={!collapsed()}>
              <Text class="text-xs text-muted-foreground">{t("common.collapse")}</Text>
            </If>
          </View>
        </Button>
      </View>
    </View>
  );
}
