// Custom 44px title bar with window drag region, global search, task indicator, theme toggle and settings.
import { keymap, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Badge, Button, Kbd } from "nsh-ui";
import { AppIcon } from "../ui/AppIcon";
import { AppLogo } from "../ui/AppLogo";
import { activeTasks, settings, patchSettings } from "../store/appStore";
import { commandPaletteOpen, navigate, route, routeTitleKey } from "./navigation";
import { toastError } from "../ui/Toast";
import { TITLE_BAR_HEIGHT } from "../lib/constants";

/** Props for {@link TitleBar}. */
export interface TitleBarProps {
  titleAreaRight: number;
}

/** Application title bar. */
export function TitleBar(props: TitleBarProps) {
  const activeCount = () => activeTasks().length;
  const title = () => t(routeTitleKey(route()) as "shell.nav_overview");
  const nextTheme = () => {
    const current = settings()?.themePreference ?? "system";
    return current === "system" ? "light" : current === "light" ? "dark" : "system";
  };
  const themeIcon = () => {
    const current = settings()?.themePreference ?? "system";
    return current === "dark" ? "moon" : current === "light" ? "sun" : "monitor";
  };
  const cycleTheme = async () => {
    try {
      await patchSettings({ themePreference: nextTheme() });
    } catch (err) {
      toastError(t("common.error"), err);
    }
  };
  return (
    <View
      class="flex-row items-center border-b border-border bg-background px-3 shrink-0"
      style={{ height: TITLE_BAR_HEIGHT }}
      desktop={{ windowDrag: true }}
    >
      <View class="flex-row items-center gap-2 w-[232px] shrink-0">
        <AppLogo size={24} />
        <Text class="text-sm font-semibold text-foreground">WSLDesktop</Text>
        <Text class="text-xs text-muted-foreground">/</Text>
        <Text class="text-xs text-muted-foreground truncate">{title()}</Text>
      </View>

      <View class="flex-1 flex-row items-center justify-center px-4">
        <View
          class="hover:bg-accent flex-row items-center gap-2 rounded-md border border-border bg-muted px-3 h-7 w-[260px]"
          role="button"
          accessibilityLabel={t("shell.command_search")}
          onPress={() => commandPaletteOpen.set(true)}
        >
          <AppIcon name="search" size={14} class="text-muted-foreground" />
          <Text class="text-xs text-muted-foreground flex-1 truncate">{t("shell.command_placeholder")}</Text>
          <Kbd>{keymap.label("mod+k")}</Kbd>
        </View>
      </View>

      <View class="flex-row items-center gap-1 shrink-0" style={{ paddingRight: props.titleAreaRight }}>
        <If when={activeCount() > 0}>
          <View
            class="hover:bg-accent flex-row items-center gap-1.5 px-2 h-7 rounded-md"
            role="button"
            accessibilityLabel={t("shell.active_tasks_badge", { count: activeCount() })}
            onPress={() => navigate({ page: "tasks" })}
          >
            <AppIcon name="loader" size={14} class="text-info animate-spin" />
            <Badge variant="info">{String(activeCount())}</Badge>
          </View>
        </If>
        <Button
          variant="ghost"
          size="sm"
          iconOnly
          accessibilityLabel={t("shell.toggle_theme")}
          onPress={() => void cycleTheme()}
        >
          <AppIcon name={themeIcon()} size={16} />
        </Button>
        <Button
          variant="ghost"
          size="sm"
          iconOnly
          accessibilityLabel={t("shell.nav_settings")}
          onPress={() => navigate({ page: "settings" })}
        >
          <AppIcon name="settings" size={16} />
        </Button>
      </View>
    </View>
  );
}
