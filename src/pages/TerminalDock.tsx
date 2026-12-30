// TerminalDock: collapsible bottom terminal panel backed by Rust ConPTY sessions and NSH Terminal.
import { Clipboard, effect, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { Terminal } from "nsh/base";
import type { TerminalRef } from "nsh/base";
import { Button, ResizablePanel, Tabs, TabsClose, TabsList, TabsTrigger, toast, Tooltip } from "nsh-ui";
import type { TerminalSession, TerminalTarget } from "wsldesktop-native";
import { AppIcon } from "../ui/AppIcon";
import { backend, patchSettings, wsl } from "../store/appStore";
import {
  closeTerminalDock,
  terminalDockHeight,
  terminalDockOpen,
  terminalMaximized,
} from "../app/navigation";
import { formatError } from "../lib/errors";
import {
  TERMINAL_DOCK_DEFAULT_HEIGHT,
  TERMINAL_DOCK_MAX_HEIGHT,
  TERMINAL_DOCK_MIN_HEIGHT,
  clampTerminalDockHeight,
} from "../lib/constants";
import {
  TERMINAL_FALLBACK_FONT,
  buildTerminalFontStack,
  isExecutableTerminalTitle,
} from "../lib/terminal";

/** One open terminal tab. */
export interface TerminalTab {
  id: number;
  title: string;
  target: TerminalTarget;
  session: TerminalSession | null;
  exitedCode: number | null;
  error: string | null;
  cols: number;
  rows: number;
}

const tabs = signal<TerminalTab[]>([]);
const activeTabId = signal<number | null>(null);
const terminalRefs = new Map<number, TerminalRef>();
const pendingOutput = new Map<number, string>();
const terminalFont = signal<string>(TERMINAL_FALLBACK_FONT);
let nextTabId = 1;
let fontRequested = false;

/** Number of open terminal tabs. */
export function terminalTabCount(): number {
  return tabs().length;
}

/** Opens a new integrated terminal tab for a target. */
export function openTerminalTab(target: TerminalTarget, title?: string): void {
  const id = nextTabId++;
  const tab: TerminalTab = {
    id,
    title: title ?? targetTitle(target),
    target,
    session: null,
    exitedCode: null,
    error: null,
    cols: 100,
    rows: 28,
  };
  tabs.update((list) => [...list, tab]);
  activeTabId.set(id);
  terminalDockOpen.set(true);
}

/** Closes a terminal tab and its ConPTY session. */
function closeTerminalTab(id: number): void {
  pendingOutput.delete(id);
  terminalRefs.delete(id);
  const tab = tabs().find((x) => x.id === id);
  if (tab?.session) {
    try {
      tab.session.close();
    } catch {
      // Session may already be closed.
    }
  }
  tabs.update((list) => list.filter((x) => x.id !== id));
  if (activeTabId() === id) {
    const remaining = tabs();
    activeTabId.set(remaining.length > 0 ? remaining[remaining.length - 1].id : null);
  }
  if (tabs().length === 0) {
    closeTerminalDock();
  }
}

/** Closes all terminal tabs (used on app quit). */
export function closeAllTerminalTabs(): void {
  for (const tab of tabs()) {
    if (tab.session) {
      try {
        tab.session.close();
      } catch {
        // Ignore teardown errors.
      }
    }
  }
  tabs.set([]);
  activeTabId.set(null);
  terminalMaximized.set(false);
}

function targetTitle(target: TerminalTarget): string {
  switch (target.kind) {
    case "wslDistro":
      return target.distro ?? t("shell.terminal_target_default_wsl");
    case "wslcContainer":
      return `container ${target.containerId ?? ""}`;
    case "wslcSession":
      return `wslc ${target.session ?? ""}`;
    case "wslcRun":
      return target.runOptions?.name ?? target.runOptions?.image ?? "wslc run";
    default:
      return defaultDistroTitle();
  }
}

function defaultDistroTitle(): string {
  const distro = wsl()?.defaultDistro?.trim();
  return distro || t("shell.terminal_target_default_wsl");
}

/** Resolves the terminal profile target for the default WSL environment. */
function defaultWslTarget(): TerminalTarget {
  return { kind: "defaultWsl" };
}

// Resolve a Nerd Font stack once per app instance so prompt glyphs render instead of tofu boxes.
function ensureTerminalFont(): void {
  if (fontRequested) return;
  fontRequested = true;
  void backend
    .listSystemFonts()
    .then((fonts) => {
      const next = buildTerminalFontStack(fonts);
      if (next !== terminalFont()) terminalFont.set(next);
    })
    .catch(() => {
      // Keep the fallback stack when font enumeration is unavailable.
    });
}

// Installed-font detection runs once per app instance and must be reset with the rest of the store.
export function resetTerminalState(): void {
  for (const tab of tabs()) {
    if (tab.session) {
      try {
        tab.session.close();
      } catch {
        // Ignore teardown errors.
      }
    }
  }
  fontRequested = false;
  terminalFont.set(TERMINAL_FALLBACK_FONT);
  terminalRefs.clear();
  pendingOutput.clear();
  tabs.set([]);
  activeTabId.set(null);
  nextTabId = 1;
}

/** Bottom terminal dock component. */
export function TerminalDock() {
  const open = () => terminalDockOpen();
  const height = () => terminalDockHeight();
  const activeId = () => activeTabId();
  const tabList = () => tabs();
  const maximized = () => terminalMaximized();
  const font = () => terminalFont();

  const updateTab = (id: number, patch: Partial<TerminalTab>) => {
    tabs.update((list) => list.map((x) => (x.id === id ? { ...x, ...patch } : x)));
  };

  const spawnForTab = (id: number) => {
    const tab = tabs().find((x) => x.id === id);
    if (!tab) return;
    if (tab.session) {
      try {
        tab.session.close();
      } catch {
        // Ignore.
      }
    }
    pendingOutput.delete(id);
    try {
      const session = backend.openTerminalSession(tab.target, tab.cols, tab.rows, (msg) => {
        if (msg.kind === "data" && msg.data) {
          const ref = terminalRefs.get(id);
          if (ref) {
            ref.write(msg.data);
          } else {
            const prev = pendingOutput.get(id) ?? "";
            pendingOutput.set(id, prev + msg.data);
          }
        } else if (msg.kind === "exit") {
          updateTab(id, { exitedCode: msg.code ?? 0 });
        } else if (msg.kind === "error" && msg.data) {
          updateTab(id, { error: msg.data });
        }
      });
      updateTab(id, { session, exitedCode: null, error: null });
      try {
        session.resize(tab.cols, tab.rows);
      } catch {
        // Ignore resize failures before layout settles.
      }
    } catch (err) {
      updateTab(id, { error: formatError(err), exitedCode: null });
    }
  };

  // Create a default tab when the dock opens with none.
  effect(() => {
    if (open() && tabList().length === 0) {
      untracked(() => openTerminalTab(defaultWslTarget()));
    }
  });

  // Detect installed Nerd Fonts as soon as the shell mounts so the first terminal opens with them.
  effect(() => {
    untracked(() => ensureTerminalFont());
  });

  // Focus the active terminal when the dock opens or switches tabs.
  effect(() => {
    if (!open()) return;
    const id = activeId();
    if (id === null) return;
    const timer = setTimeout(() => {
      terminalRefs.get(id)?.focus();
    }, 60);
    return () => clearTimeout(timer);
  });

  const paste = async () => {
    const id = activeId();
    if (id === null) return;
    try {
      const text = await Clipboard.readText();
      if (text) {
        const tab = tabs().find((x) => x.id === id);
        tab?.session?.write(text);
      }
    } catch {
      toast(t("shell.terminal_paste"), { kind: "warning", description: t("common.error") });
    }
  };

  const toggleHeight = () => {
    const next = clampTerminalDockHeight(
      height() >= 400 ? TERMINAL_DOCK_DEFAULT_HEIGHT : TERMINAL_DOCK_MAX_HEIGHT,
    );
    terminalDockHeight.set(next);
    void patchSettings({ terminalDockHeight: next }).catch(() => { });
  };

  return (
    <If when={open()}>
      <ResizablePanel
        preferredSize={height()}
        minSize={maximized() ? 0 : TERMINAL_DOCK_MIN_HEIGHT}
        maxSize={maximized() ? null : TERMINAL_DOCK_MAX_HEIGHT}
        onResize={({ size }) => {
          if (maximized()) return;
          const next = clampTerminalDockHeight(size);
          if (next === height()) return;
          terminalDockHeight.set(next);
          void patchSettings({ terminalDockHeight: next }).catch(() => { });
        }}
      >
        <View
          testID="terminal-dock-panel"
          class="flex-1 min-h-0 min-w-0 bg-surface-sunken flex-col"
        >
          <View class="flex-row items-center justify-between gap-2 px-2 h-9 border-b border-border-subtle bg-card">
            <View class="flex-row items-center gap-1 min-w-0 flex-1">
              <Tabs value={activeId() === null ? null : String(activeId())} onChange={({ value }) => activeTabId.set(Number(value))}>
                <TabsList variant="line" size="sm" overflow="scroll">
                  <Each of={tabList()} key={(tab) => tab.id}>
                    {(tab) => (
                      <TabsTrigger value={String(tab().id)} onClose={() => closeTerminalTab(tab().id)}>
                        <View class="flex-row items-center gap-1.5 min-w-0">
                          <AppIcon
                            name="terminal"
                            size={12}
                            class={activeId() === tab().id ? "text-foreground" : "text-muted-foreground"}
                          />
                          <Text class="truncate">{tab().title}</Text>
                        </View>
                        <TabsClose accessibilityLabel={t("shell.terminal_close_tab")} />
                      </TabsTrigger>
                    )}
                  </Each>
                </TabsList>
              </Tabs>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_new")}
                tooltip={<Tooltip>{t("shell.terminal_new")}</Tooltip>}
                onPress={() => openTerminalTab(defaultWslTarget())}
              >
                <AppIcon name="plus" size={14} />
              </Button>
            </View>
            <View class="flex-row items-center gap-0.5 shrink-0">
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_paste")}
                tooltip={<Tooltip>{t("shell.terminal_paste")}</Tooltip>}
                onPress={() => void paste()}
              >
                <AppIcon name="clipboardPaste" size={14} />
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_copy")}
                tooltip={<Tooltip>{t("shell.terminal_copy")}</Tooltip>}
                onPress={() => {
                  const id = activeId();
                  if (id === null) return;
                  const ref = terminalRefs.get(id);
                  if (!ref) return;
                  void ref.text().then((text) => {
                    if (text) return Clipboard.writeText(text);
                  }).then(() => {
                    toast(t("common.copied"), { kind: "success", duration: 1800 });
                  }).catch(() => {
                    toast(t("common.error"), { kind: "error" });
                  });
                }}
              >
                <AppIcon name="copy" size={14} />
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_restart")}
                tooltip={<Tooltip>{t("shell.terminal_restart")}</Tooltip>}
                onPress={() => {
                  const id = activeId();
                  if (id !== null) spawnForTab(id);
                }}
              >
                <AppIcon name="refresh" size={14} />
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_maximize")}
                tooltip={<Tooltip>{t("shell.terminal_maximize")}</Tooltip>}
                onPress={toggleHeight}
              >
                <AppIcon name="panelBottom" size={14} />
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={
                  maximized()
                    ? t("shell.terminal_exit_maximize")
                    : t("shell.terminal_enter_maximize")
                }
                tooltip={
                  <Tooltip>
                    {maximized()
                      ? t("shell.terminal_exit_maximize")
                      : t("shell.terminal_enter_maximize")}
                  </Tooltip>
                }
                onPress={() => terminalMaximized.update((v) => !v)}
              >
                <AppIcon name={maximized() ? "minimize" : "maximize"} size={14} />
              </Button>
              <Button
                variant="ghost"
                size="xs"
                iconOnly
                accessibilityLabel={t("shell.terminal_hide")}
                tooltip={<Tooltip>{t("shell.terminal_hide")}</Tooltip>}
                onPress={() => closeTerminalDock()}
              >
                <AppIcon name="x" size={14} />
              </Button>
            </View>
          </View>
          <View class="flex-1 min-h-0 bg-background">
            <If
              when={tabList().length > 0}
              else={
                <View class="flex-1 items-center justify-center">
                  <Text class="text-xs text-muted-foreground">{t("shell.terminal_empty")}</Text>
                </View>
              }
            >
              <Each of={tabList()} key={(tab) => tab.id}>
                {(tab) => (
                  <View
                    class="flex-1 min-h-0"
                    style={activeId() === tab().id ? undefined : { display: "none" }}
                  >
                    <If when={!!tab().error}>
                      <Text class="text-xs text-destructive p-2">{tab().error ?? ""}</Text>
                    </If>
                    <Terminal
                      class="flex-1 min-h-0 bg-background p-2"
                      testID="terminal-dock-surface"
                      ref={(r) => {
                        terminalRefs.set(tab().id, r);
                        // Flush any output that arrived before the view mounted.
                        const pending = pendingOutput.get(tab().id);
                        if (pending) {
                          pendingOutput.delete(tab().id);
                          r.write(pending);
                        }
                        // Spawn the ConPTY session once the terminal view is ready.
                        const current = tabs().find((x) => x.id === tab().id);
                        if (current && !current.session && current.exitedCode === null && !current.error) {
                          spawnForTab(tab().id);
                        }
                      }}
                      fontFamily={font()}
                      fontSize={13}
                      lineHeight={18}
                      scrollback={4000}
                      accessibilityLabel={tab().title}
                      onData={({ data }) => {
                        const current = tabs().find((x) => x.id === tab().id);
                        if (current?.session && current.exitedCode === null) {
                          try {
                            current.session.write(data);
                          } catch {
                            // Session closed.
                          }
                        }
                      }}
                      onResize={({ cols, rows }) => {
                        if (cols < 2 || rows < 2) return;
                        updateTab(tab().id, { cols, rows });
                        const current = tabs().find((x) => x.id === tab().id);
                        if (current?.session) {
                          try {
                            current.session.resize(cols, rows);
                          } catch {
                            // Session closed.
                          }
                        }
                      }}
                      onTitleChange={({ title }) => {
                        if (title && !isExecutableTerminalTitle(title)) {
                          updateTab(tab().id, { title });
                        }
                      }}
                    />
                    <If when={tab().exitedCode !== null}>
                      <View class="flex-row items-center justify-between px-3 py-1 border-t border-border-subtle bg-card">
                        <Text class="text-xs text-muted-foreground">
                          {t("shell.terminal_exited", { code: tab().exitedCode ?? 0 })}
                        </Text>
                        <Button variant="outline" size="xs" onPress={() => spawnForTab(tab().id)}>
                          <Text>{t("shell.terminal_restart")}</Text>
                        </Button>
                      </View>
                    </If>
                  </View>
                )}
              </Each>
            </If>
          </View>
        </View>
      </ResizablePanel>
    </If>
  );
}
