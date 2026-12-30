// AppShell: root layout, backend initialization, theme/locale/font application, shortcuts, tray, close/quit guards.
import { effect, keymap, lifecycle, setColorScheme, setTheme, signal, Text, untracked, View } from "nsh";
import { t, setLocale } from "nsh/i18n";
import { Application, Tray, Window } from "nsh/desktop";
import type { WindowRef } from "nsh/desktop";
import { ResizablePanel, ResizablePanelGroup, Toaster } from "nsh-ui";
import { AppLogo } from "../ui/AppLogo";
import iconAsset from "../../assets/icon.svg";
import { LoadingState } from "../ui/Layout";
import { toastError, toastInfo } from "../ui/Toast";
import {
  activeTasks,
  applyMirrorBatch,
  backend,
  hasNonInterruptibleTask,
  patchSettings,
  ready,
  refreshAll,
  refreshError,
  resetMirrorState,
  setCommandLog,
  setHostStatus,
  setSettings,
  setTasks,
  setWsl,
  setWslc,
  settings,
  subscribeBackend,
  windowFocused,
  wsl,
  wslc,
  wslcResources,
} from "../store/appStore";
import {
  canGoBack,
  commandPaletteOpen,
  focusContainer,
  goBack,
  navigate,
  resetNavigation,
  route,
  sidebarCollapsed,
  sidebarWidth,
  terminalDockHeight,
  terminalMaximized,
  toggleTerminalDock,
  type WslcTab,
} from "./navigation";
import {
  clampSidebarWidth,
  clampTerminalDockHeight,
  REFRESH_INTERVAL_MS,
  TITLE_BAR_HEIGHT,
} from "../lib/constants";
import { BASE_THEME_CSS_VARS } from "../lib/theme";
import { TitleBar } from "./TitleBar";
import { Sidebar } from "./Sidebar";
import { StatusBar } from "./StatusBar";
import { CommandPalette } from "./CommandPalette";
import { OverviewPage } from "../pages/Overview";
import { DistrosPage } from "../pages/Distros";
import { DistroDetailPage } from "../pages/DistroDetail";
import { WslcPage } from "../pages/Wslc";
import { TasksPage } from "../pages/Tasks";
import { SettingsPage } from "../pages/Settings";
import { TerminalDock, resetTerminalState } from "../pages/TerminalDock";
import { InstallDialog } from "../pages/InstallDialog";
import { RunContainerDialog } from "../pages/RunContainerDialog";
import { PullImageDialog } from "../pages/ResourceDialogs";
import {
  GlobalDialogs,
  closeDialogOpen,
  nonInterruptibleOpen,
  performQuit,
  quitConfirmKind,
  resolveQuitConfirmation,
} from "../components/GlobalDialogs";

/** Props for {@link AppShell}. */
export interface AppShellProps {
  win: WindowRef | null;
}

/** Root application shell. */
export function AppShell(props: AppShellProps) {
  const initError = signal<string | null>(null);
  const installOpen = signal(false);
  const runContainerOpen = signal(false);
  const pullImageOpen = signal(false);
  const titleAreaRight = signal(0);

  // One-time initialization: subscribe, load initial state, apply appearance, bind shortcuts/tray.
  effect(() => {
    let disposed = false;
    // Clear any stale mirrors/navigation from a previous app instance (e.g. test harness reuse).
    untracked(() => {
      resetMirrorState();
      resetNavigation();
      resetTerminalState();
    });
    const stopSubscriptions = subscribeBackend();

    const init = async () => {
      try {
        const info = await backend.init();
        const [cfg, wslSnap, wslcSnap, taskList, cmds, host] = await Promise.all([
          backend.getSettings(),
          backend.refreshWsl(),
          backend.refreshWslc(),
          backend.tasks(),
          backend.commandLog(),
          backend.hostStatus(),
        ]);
        if (disposed) return;
        applyMirrorBatch(() => {
          setSettings(cfg);
          setWsl(wslSnap);
          setWslc(wslcSnap);
          setTasks(taskList);
          setCommandLog(cmds);
          setHostStatus(host);
        });
        sidebarCollapsed.set(cfg.sidebarCollapsed);
        sidebarWidth.set(clampSidebarWidth(cfg.sidebarWidth));
        terminalDockHeight.set(clampTerminalDockHeight(cfg.terminalDockHeight));
        ready.set(true);

        if (info.warnings.length > 0) {
          toastInfo(t("common.warning"), info.warnings.join("; "));
        }

        // Handle --autostart launch flag.
        const launch = Application.launch();
        if (launch.args.includes("--autostart")) {
          if (cfg.autostartStartMinimized) {
            props.win?.hide();
          }
          const delay = Math.max(0, cfg.autostartDelaySecs) * 1000;
          setTimeout(() => {
            if (disposed) return;
            try {
              backend.startWorkloadAutostart(cfg);
            } catch (err) {
              toastError(t("common.error"), err);
            }
          }, delay);
        }
      } catch (err) {
        if (!disposed) {
          initError.set(err instanceof Error ? err.message : String(err));
        }
      }
    };
    void init();

    return () => {
      disposed = true;
      stopSubscriptions();
    };
  });

  // Surface global refresh failures once.
  effect(() => {
    const err = refreshError();
    if (!err) return;
    untracked(() => {
      refreshError.set(null);
      toastError(t("common.error"), err);
    });
  });

  // Apply theme preference only when it changes.
  let lastAppliedTheme: string | null = null;
  effect(() => {
    const pref = settings()?.themePreference ?? "system";
    if (pref === lastAppliedTheme) return;
    lastAppliedTheme = pref;
    untracked(() => {
      setColorScheme(pref === "light" ? "light" : pref === "dark" ? "dark" : "system");
    });
  });

  // Apply locale preference only when it changes.
  let lastAppliedLocale: string | null = null;
  effect(() => {
    const pref = settings()?.localePreference ?? "system";
    if (pref === lastAppliedLocale) return;
    lastAppliedLocale = pref;
    untracked(() => {
      setLocale(pref === "system" ? null : pref);
    });
  });

  // Apply custom UI font family only when it actually changes.
  // `setTheme` replaces the app theme whole, so the full base theme is passed with the font override.
  let lastAppliedFont: string | null | undefined = undefined;
  effect(() => {
    const font = settings()?.uiFontFamily?.trim() || null;
    if (font === lastAppliedFont) return;
    lastAppliedFont = font;
    untracked(() => {
      if (font) {
        setTheme({
          cssVars: {
            theme: {
              ...BASE_THEME_CSS_VARS.theme,
              "font-sans": `${font}, ${BASE_THEME_CSS_VARS.theme["font-sans"]}`,
            },
            light: BASE_THEME_CSS_VARS.light,
            dark: BASE_THEME_CSS_VARS.dark,
          },
        });
      } else {
        setTheme(null);
      }
    });
  });

  // Track window focus for polling pauses.
  effect(() => {
    const win = props.win;
    if (!win) return;
    const off = win.on("focusChange", ({ focused }) => {
      windowFocused.set(focused);
    });
    return () => off();
  });

  // Windows caption buttons occupy roughly 138 points on the right of a hidden title bar.
  titleAreaRight.set(138);

  // Periodic refresh for WSL/WSLC while active and focused.
  effect(() => {
    if (!ready() || !windowFocused() || lifecycle() !== "active") return;
    const id = setInterval(() => {
      void backend.refreshWsl().catch(() => { });
      void backend.refreshWslc().catch(() => { });
    }, REFRESH_INTERVAL_MS);
    return () => clearInterval(id);
  });

  // Leaving maximized terminal when the user navigates to another page from the sidebar.
  effect(() => {
    route();
    untracked(() => terminalMaximized.set(false));
  });

  // Global shortcuts.
  effect(() => {
    const stops: (() => void)[] = [];
    stops.push(
      keymap.bind("mod+k", () => commandPaletteOpen.set(true), { when: "always" }),
    );
    stops.push(
      keymap.bind("mod+shift+p", () => commandPaletteOpen.set(true), { when: "always" }),
    );
    stops.push(keymap.bind("f5", () => void refreshAll()));
    stops.push(keymap.bind("mod+r", () => void refreshAll()));
    stops.push(
      keymap.bind("mod+b", () => {
        const next = !sidebarCollapsed();
        sidebarCollapsed.set(next);
        void patchSettings({ sidebarCollapsed: next }).catch(() => { });
      }),
    );
    stops.push(
      keymap.bind("mod+j", () => toggleTerminalDock()),
    );
    stops.push(keymap.bind("mod+1", () => navigate({ page: "overview" })));
    stops.push(keymap.bind("mod+2", () => navigate({ page: "distros" })));
    stops.push(keymap.bind("mod+3", () => navigate({ page: "wslc", tab: "containers" })));
    stops.push(keymap.bind("mod+4", () => navigate({ page: "tasks" })));
    stops.push(keymap.bind("mod+5", () => navigate({ page: "settings" })));
    stops.push(keymap.bind("mod+,", () => navigate({ page: "settings" })));
    stops.push(
      keymap.bind("alt+left", () => {
        if (canGoBack()) goBack();
      }),
    );
    return () => {
      for (const stop of stops) {
        try {
          stop();
        } catch {
          // Shortcut cleanup is best-effort.
        }
      }
    };
  });

  // Tray icon and dynamic menu.
  effect(() => {
    const count = activeTasks().length;
    const distros = wsl()?.distros ?? [];
    Tray.set({
      icon: iconAsset,
      tooltip: t("shell.tray_tooltip", { count }),
      menu: [
        {
          label: t("shell.tray_show"),
          onSelect: () => {
            props.win?.show();
            props.win?.focus();
          },
        },
        {
          label: t("shell.tray_refresh"),
          onSelect: () => void refreshAll(),
        },
        { type: "separator" },
        {
          label: t("shell.tray_distros"),
          submenu: distros.slice(0, 10).map((d) => ({
            label: d.name,
            onSelect: () => {
              props.win?.show();
              props.win?.focus();
              navigate({ page: "distro", name: d.name });
            },
          })),
        },
        {
          label: t("shell.tray_containers"),
          submenu: [
            {
              label: t("shell.nav_wslc_containers"),
              onSelect: () => {
                props.win?.show();
                props.win?.focus();
                navigate({ page: "wslc", tab: "containers" });
              },
            },
            ...wslcResources()
              .filter((r) => r.kind === "container")
              .slice(0, 10)
              .map((container) => ({
                label: container.name || container.id,
                onSelect: () => {
                  props.win?.show();
                  props.win?.focus();
                  focusContainer.set({ session: container.session, id: container.id });
                  navigate({ page: "wslc", tab: "containers" });
                },
              })),
          ],
        },
        {
          label: t("shell.tray_shutdown_wsl"),
          onSelect: () => {
            try {
              backend.wslAction({ kind: "shutdown" });
            } catch (err) {
              toastError(t("common.error"), err);
            }
          },
        },
        { type: "separator" },
        {
          label: t("shell.tray_quit"),
          onSelect: () => requestQuit(),
        },
      ],
      onClick: () => {
        props.win?.show();
        props.win?.focus();
      },
    });
    return () => {
      Tray.set(null);
    };
  });

  // System quit request interception (logout / shutdown).
  effect(() => {
    Application.setQuitRequestOptions({ system: true });
    const off = Application.on("quitRequest", () => {
      if (hasNonInterruptibleTask()) {
        Application.cancelQuitRequest();
        nonInterruptibleOpen.set(true);
      } else {
        Application.quit();
      }
    });
    return () => off();
  });

  // Second instance: bring the main window to front.
  effect(() => {
    const off = Application.on("secondInstance", () => {
      props.win?.show();
      props.win?.focus();
    });
    return () => off();
  });

  const requestQuit = () => {
    if (hasNonInterruptibleTask()) {
      nonInterruptibleOpen.set(true);
      return;
    }
    const kind = resolveQuitConfirmation();
    if (kind === "none") {
      void performQuit();
    } else {
      quitConfirmKind.set(kind);
    }
  };

  const hideToTray = () => {
    props.win?.hide();
  };

  const curRoute = () => route();

  return (
    <View class="flex-1 min-h-0 bg-background">
      <If
        when={ready()}
        else={
          <View class="flex-1 items-center justify-center bg-background gap-3">
            <View class="flex-row items-center gap-2">
              <AppLogo size={32} />
              <Text class="text-base font-semibold text-foreground">WSLDesktop</Text>
            </View>
            <LoadingState rows={3} class="w-[420px]" />
          </View>
        }
      >
        <View class="flex-1 min-h-0 flex-col">
          <TitleBar titleAreaRight={titleAreaRight()} />
          <View class="flex-1 min-h-0 min-w-0">
            <ResizablePanelGroup
              axis="horizontal"
              disabled={sidebarCollapsed()}
              handleAccessibilityLabel={t("shell.resize_sidebar")}
            >
              <Sidebar />
              <ResizablePanel>
                <View class="flex-1 min-w-0 min-h-0 flex-col bg-background">
                  <View class="flex-1 min-h-0 min-w-0">
                    <ResizablePanelGroup
                      axis="vertical"
                      disabled={terminalMaximized()}
                      handleAccessibilityLabel={t("shell.resize_terminal")}
                      handleClass={terminalMaximized() ? "opacity-0" : null}
                    >
                      <ResizablePanel
                        preferredSize={terminalMaximized() ? 0 : null}
                        minSize={terminalMaximized() ? 0 : 100}
                        maxSize={terminalMaximized() ? 0 : null}
                      >
                        <View testID="main-workspace" class="flex-1 min-h-0 min-w-0 overflow-hidden">
                          <If when={curRoute().page === "overview"}>
                            <OverviewPage onOpenInstall={() => installOpen.set(true)} />
                          </If>
                          <If when={curRoute().page === "distros"}>
                            <DistrosPage />
                          </If>
                          <If when={curRoute().page === "distro"}>
                            <DistroDetailPage name={(curRoute() as { page: "distro"; name: string }).name} />
                          </If>
                          <If when={curRoute().page === "wslc"}>
                            <WslcPage tab={(curRoute() as { page: "wslc"; tab: WslcTab }).tab} />
                          </If>
                          <If when={curRoute().page === "tasks"}>
                            <TasksPage initialTab={(curRoute() as { page: "tasks"; tab?: "active" | "commands" }).tab} />
                          </If>
                          <If when={curRoute().page === "settings"}>
                            <SettingsPage
                              initialSection={
                                (curRoute() as { page: "settings"; section?: "general" }).section
                              }
                            />
                          </If>
                        </View>
                      </ResizablePanel>
                      <TerminalDock />
                    </ResizablePanelGroup>
                  </View>
                  <If when={!terminalMaximized()}>
                    <StatusBar />
                  </If>
                </View>
              </ResizablePanel>
            </ResizablePanelGroup>
          </View>
        </View>

        <CommandPalette
          onOpenInstall={() => installOpen.set(true)}
          onOpenRunContainer={() => runContainerOpen.set(true)}
          onOpenPullImage={() => pullImageOpen.set(true)}
          onOpenExportDiagnostics={() => navigate({ page: "settings", section: "diagnostics" })}
          onOpenUpdateCheck={() => navigate({ page: "settings", section: "updates" })}
        />
        <InstallDialog open={installOpen()} onOpenChange={(o: boolean) => installOpen.set(o)} />
        <RunContainerDialog
          open={runContainerOpen()}
          onOpenChange={(o: boolean) => runContainerOpen.set(o)}
          session={
            (wslc()?.sessions ?? []).find((s) => s.isAccessible)?.name ?? "default"
          }
        />
        <PullImageDialog
          open={pullImageOpen()}
          onOpenChange={(o: boolean) => pullImageOpen.set(o)}
          session={
            (wslc()?.sessions ?? []).find((s) => s.isAccessible)?.name ?? "default"
          }
        />
        <GlobalDialogs onHideToTray={hideToTray} onQuitNow={() => void performQuit()} />
        <Toaster />
      </If>

      <If when={initError()}>
        <View class="absolute inset-0 items-center justify-center bg-background p-8">
          <Text class="text-sm text-destructive">{initError() ?? ""}</Text>
        </View>
      </If>
    </View>
  );
}

// Bind the window close handler through a small wrapper so the root owns closeOnPress behavior.
/** Root app component with window chrome wiring. */
export function AppRoot() {
  const win = signal<WindowRef | null>(null);
  return (
    <Window
      id="main"
      title="WSLDesktop"
      defaultSize={{ width: 1280, height: 800 }}
      minSize={{ width: 960, height: 620 }}
      titleBar={{ style: "hidden", height: TITLE_BAR_HEIGHT }}
      restoreBounds
      closeOnPress={false}
      onClosePress={() => {
        if (hasNonInterruptibleTask()) {
          nonInterruptibleOpen.set(true);
          return;
        }
        const action = settings()?.closeAction ?? "ask";
        if (action === "minimizeToTray") {
          win()?.hide();
          return;
        }
        if (action === "quit") {
          const kind = resolveQuitConfirmation();
          if (kind === "none") void performQuit();
          else quitConfirmKind.set(kind);
          return;
        }
        closeDialogOpen.set(true);
      }}
      onFocusChange={({ focused }) => windowFocused.set(focused)}
      ref={(w) => win.set(w)}
    >
      <AppShell win={win()} />
    </Window>
  );
}
