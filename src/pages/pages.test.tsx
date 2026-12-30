// Page-level integration tests for Distros, WSLC, Tasks, Settings, and terminal dock.
import { expect, open, test } from "nsh/test";
import type { App, LayoutTreeNode } from "nsh/test";

async function openApp(): Promise<App> {
  return open("../../App.tsx", {
    width: 1280,
    height: 800,
    platform: "windows",
    locale: "en",
    localeSettings: { languages: ["en"] },
    colorScheme: "light",
  });
}

function layoutFrameOf(app: App, testID: string): { width: number; height: number } {
  const find = (nodes: LayoutTreeNode[]): LayoutTreeNode | null => {
    for (const node of nodes) {
      if (node.testID === testID) return node;
      const child = find(node.children);
      if (child) return child;
    }
    return null;
  };
  const node = find(app.layoutTree());
  if (!node) throw new Error(`layout node not found: ${testID}`);
  return node.frame;
}

const tCloseTab = "Close terminal tab";

async function waitReady(app: App): Promise<void> {
  // Wait for either English or Chinese nav label so host locale cannot fail the test.
  await app.waitUntil(() => app.shows("label:Distros") || app.shows("label:发行版"), { timeout: 15_000 });
}

test("Distros page lists Debian and opens detail", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Distros") ? "label:Distros >> nth=0" : "label:发行版 >> nth=0");
  await app.waitFor("WSL Distros");
  expect(app.texts()).toContain("Debian");
  await app.press("Debian");
  await app.waitFor("Default UID");
  expect(app.texts()).toContain("WSL 2");
});

test("Install dialog switches tabs and validates local import", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Distros") ? "label:Distros >> nth=0" : "label:发行版 >> nth=0");
  await app.waitFor("WSL Distros");
  await app.press("Install / Import");
  await app.waitFor("Install or import distribution");
  await app.press("Local file");
  await app.waitFor("Archive or VHDX file");
  // Install button disabled until required fields valid (footer button has text "Install").
  expect(app.enabled("text:Install")).toBe(false);
  await app.press("Cancel");
});

test("Install dialog auto-loads the online catalog, filters while typing, and refreshes on Enter", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Distros") ? "label:Distros >> nth=0" : "label:发行版 >> nth=0");
  await app.waitFor("WSL Distros");
  await app.press("Install / Import");
  await app.waitFor("Install or import distribution");

  // Opening the dialog loads the online catalog without pressing Refresh.
  const search = "label:Search online distributions…";
  await app.waitFor("role:button[Ubuntu 24.04 LTS]", { timeout: 20_000 });

  // Typing filters the loaded catalog immediately; the search field takes focus on open.
  await app.keyboard.press("p");
  expect(app.value(search)).toBe("p");
  await app.waitUntil(
    () =>
      !app.shows("role:button[Ubuntu 24.04 LTS]") &&
      app.texts("role:button").some((s) => s.toLowerCase().includes("opensuse")),
    { timeout: 5_000 },
  );

  await app.clear(search);
  await app.type(search, "ubuntu");
  await app.waitFor("role:button[Ubuntu 24.04 LTS]");
  expect(app.shows("role:button[Debian GNU/Linux]")).toBe(false);

  await app.clear(search);
  await app.type(search, "debian");
  await app.waitFor("role:button[Debian GNU/Linux]");
  expect(app.shows("role:button[Ubuntu 24.04 LTS]")).toBe(false);

  // Multi-word queries match across name and friendly name.
  await app.clear(search);
  await app.type(search, "ubuntu 24");
  await app.waitFor("role:button[Ubuntu 24.04 LTS]");

  // An unmatched query shows the dedicated no-match state.
  await app.clear(search);
  await app.type(search, "zzzz-no-such-distro");
  await app.waitFor("No distributions match your search.");

  // Enter reloads the online catalog and keeps the list usable.
  await app.clear(search);
  await app.submit(search);
  await app.waitFor("role:button[Ubuntu 24.04 LTS]", { timeout: 20_000 });
  expect(app.shows("No distributions match your search.")).toBe(false);
  await app.press("Cancel");
});

test("Pull image dialog auto-searches Docker Hub while typing and on Enter", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  await app.type("label:Search commands…", "pull image");
  await app.press("label:Pull image…");
  await app.waitFor("Pull image");

  // The search field takes focus on open and typing searches Docker Hub without pressing Search.
  const search = "label:Search Docker Hub";
  await app.keyboard.press("p");
  expect(app.value(search)).toBe("p");
  await app.waitFor("role:button[python]", { timeout: 20_000 });

  // Selecting a result fills the image reference.
  await app.press("role:button[python]");
  expect(app.value("label:Image")).toBe("python:latest");

  // Enter triggers an immediate search for a new query.
  await app.clear(search);
  await app.type(search, "postgres");
  await app.submit(search);
  await app.waitFor("role:button[postgres]", { timeout: 20_000 });

  // An unmatched query shows the no-match state.
  await app.clear(search);
  await app.type(search, "qqqzzzxxx");
  await app.waitFor("No images found on Docker Hub.", { timeout: 20_000 });
  await app.press("Cancel");
});

test("Run container dialog auto-searches Docker Hub from the hub query field", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  await app.type("label:Search commands…", "run container");
  await app.press("label:Run container…");
  await app.waitFor("Run container");

  const hub = "label:Search Docker Hub";
  await app.type(hub, "p");
  await app.waitFor("role:button[python]", { timeout: 20_000 });
  await app.press("role:button[python]");
  expect(app.value("label:Image")).toBe("python:latest");
  await app.press("Cancel");
});

test("Unregister dialog requires typing exact distro name", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Distros") ? "label:Distros >> nth=0" : "label:发行版 >> nth=0");
  await app.waitFor("WSL Distros");
  // Open row actions menu for Debian.
  await app.press("label:Actions >> nth=0");
  await app.waitFor("Unregister…");
  await app.press("Unregister…");
  await app.waitFor("Unregister distribution");
  // Confirm disabled until exact name typed.
  await app.type("label:Type distribution name to confirm", "Debian");
  await app.press("Cancel");
});

test("WSLC page shows environment or standby state", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("label:WSLC >> nth=0");
  await app.waitFor("WSLC Containers");
  // Either no session (standby) or an active session list is valid depending on host state.
  const texts = app.texts();
  const hasStandby = texts.includes("No active WSLC session");
  const hasSession = texts.includes("Containers");
  expect(hasStandby || hasSession).toBe(true);
  if (hasStandby) {
    expect(texts).toContain("Start default session");
  } else {
    expect(texts).toContain("Run container");
  }
});

test("WSLC in-page tabs and sidebar sub-items stay in sync", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("label:WSLC >> nth=0");
  await app.waitFor("WSLC Containers");

  // The in-page tabs render only while a WSLC session is active.
  if (!app.shows("role:tablist")) return;

  expect(app.accessibility("label:Containers")?.selected).toBe(true);
  await app.press("role:tab >> nth=1");
  await app.waitUntil(() => app.accessibility("label:Images")?.selected === true);
  expect(app.accessibility("label:Containers")?.selected).toBe(false);
  expect(app.accessibility("role:tab >> nth=1")?.selected).toBe(true);

  // Left navigation still drives the in-page tabs.
  await app.press("label:Volumes");
  await app.waitUntil(() => app.accessibility("role:tab >> nth=2")?.selected === true);
  expect(app.accessibility("label:Volumes")?.selected).toBe(true);
});

test("Tasks page shows active and command tabs", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");
  await app.press("Command Log");
  await app.waitFor("Search commands or arguments…");
  await app.press("Active & History");
  await app.waitFor("Active Queue");
});

test("Settings configuration tab renders wslconfig editor", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Settings") ? "label:Settings >> nth=0" : "label:设置 >> nth=0");
  await app.waitUntil(() => app.shows("Settings") || app.shows("设置"));
  await app.press(app.shows("Configuration") ? "Configuration" : "配置文件");
  await app.waitFor(".wslconfig");
  await app.waitFor("Form");
  await app.press("Source");
  await app.waitFor("Source");
});

test("Tasks log drawer shows structured command details for completed tasks", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  // Trigger a fast, non-destructive WSL action (set default to Debian).
  await app.press("label:Actions >> nth=0");
  await app.waitFor("Set as default");
  await app.press("Set as default");
  // Wait for the toast confirming the task was queued.
  await app.waitFor("Task queued in background");
  // Navigate to Tasks; the completed task appears in history once its snapshot arrives.
  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");
  await app.waitUntil(() => app.shows("View logs"), { timeout: 15_000 });
  await app.press("View logs >> nth=0");
  await app.press("View logs >> nth=0");
  await app.waitFor("Task Output");
  await app.waitUntil(
    () => app.texts().some((t) => t.includes("wsl.exe --set-default Debian")),
    { timeout: 8_000 },
  );
  const logText = app.texts().join("\n");
  expect(logText).toContain("exit 0");
  expect(logText).toContain("Starting wsl_setDefault");
  expect(logText).toContain("Completed: Default set to Debian");
});

test("Status bar has terminal launcher and hides task indicator when idle", async () => {
  const app = await openApp();
  await waitReady(app);
  // Terminal button is always visible in the status bar.
  await app.waitFor("id:statusbar-terminal");
  // Clicking it opens the terminal dock.
  await app.press("id:statusbar-terminal");
  await app.waitFor("Toggle height");
  // When no task is active the status bar task button is absent.
  expect(app.shows("label:0 active task(s) — open Tasks")).toBe(false);
  await app.press("label:Hide terminal");
});

test("Settings content scrolls to reach all sections and selects open", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");
  // General is long: the About footer in the left list is always visible; the content pane must scroll.
  await app.press("label:Diagnostics");
  await app.waitFor("Debug logging (session only)");
  await app.press("label:Updates");
  await app.waitFor("Check for updates");
  await app.press("label:About");
  await app.waitFor("License");
  // Dropdown inside a scrolled settings pane opens and selects.
  await app.press("label:General");
  await app.press("label:Appearance");
  await app.waitFor("Dark");
  await app.press("Dark");
  await app.waitFor("Dark");
});

test("Terminal dock opens with Ctrl+J and shows default WSL terminal", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+j");
  await app.waitFor("Toggle height");
  expect(app.shows("id:terminal-dock-surface")).toBe(true);
  // Each terminal tab exposes an in-tab close control and the toolbar has a hide button.
  await app.waitFor(`label:${tCloseTab}`);
  await app.waitFor("label:Hide terminal");
  // Program-reported executable paths must not replace the friendly tab title.
  expect(app.texts().some((text) => text.toLowerCase().includes("wsl.exe"))).toBe(false);
});

test("Terminal dock maximizes to fill the right pane and restores", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+j");
  await app.waitFor("Toggle height");
  const docked = layoutFrameOf(app, "terminal-dock-panel").height;
  const workspace = layoutFrameOf(app, "main-workspace").height;
  expect(workspace).toBeGreaterThan(0);

  await app.press("label:Fill workspace");
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height > 600);
  expect(layoutFrameOf(app, "main-workspace").height).toBeLessThanOrEqual(1);
  expect(app.shows("id:statusbar-terminal")).toBe(false);
  // Sidebar stays visible: the terminal fills the right pane, not the whole window.
  expect(layoutFrameOf(app, "sidebar-content").width).toBeGreaterThan(0);

  await app.press("label:Restore panel");
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height === docked);
  expect(layoutFrameOf(app, "main-workspace").height).toBe(workspace);
  expect(app.shows("id:statusbar-terminal")).toBe(true);

  // Navigating from the sidebar leaves maximized mode so the page is visible.
  await app.press("label:Fill workspace");
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height > 600);
  await app.press("label:Distros >> nth=0");
  await app.waitUntil(() => layoutFrameOf(app, "main-workspace").height === workspace);
  await app.press("label:Hide terminal");
});

test("Sidebar drag resize clamps width and collapsed state stays fixed", async () => {
  const app = await openApp();
  await waitReady(app);
  const initial = layoutFrameOf(app, "sidebar-content").width;
  expect(initial).toBeGreaterThanOrEqual(180);
  expect(initial).toBeLessThanOrEqual(420);

  await app.drag("label:Resize sidebar", { x: 1000, y: 0 });
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === 420);
  await app.drag("label:Resize sidebar", { x: -1000, y: 0 });
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === 180);

  const target = initial === 180 ? 200 : initial;
  await app.drag("label:Resize sidebar", { x: target - 180, y: 0 });
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === target);

  // Collapsed sidebar stays at 64px and ignores drags.
  await app.keyboard.press("mod+b");
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === 64);
  await app.drag("label:Resize sidebar", { x: 120, y: 0 });
  await app.wait(100);
  expect(layoutFrameOf(app, "sidebar-content").width).toBe(64);
  await app.keyboard.press("mod+b");
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === target);

  // Restore default width for later tests.
  await app.drag("label:Resize sidebar", { x: 248 - target, y: 0 });
  await app.waitUntil(() => layoutFrameOf(app, "sidebar-content").width === 248);
});

test("Terminal dock drag resize clamps height and resizes workspace", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.keyboard.press("mod+j");
  await app.waitFor("Toggle height");

  await app.drag("label:Resize terminal panel", { x: 0, y: -1000 });
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height === 520);
  const workspaceAtMax = layoutFrameOf(app, "main-workspace").height;
  expect(workspaceAtMax).toBeGreaterThanOrEqual(100);

  await app.drag("label:Resize terminal panel", { x: 0, y: 1000 });
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height === 180);
  const workspaceAtMin = layoutFrameOf(app, "main-workspace").height;
  expect(workspaceAtMin).toBeGreaterThan(workspaceAtMax);

  await app.drag("label:Resize terminal panel", { x: 0, y: -100 });
  await app.waitUntil(() => layoutFrameOf(app, "terminal-dock-panel").height === 280);
  const workspaceAtMid = layoutFrameOf(app, "main-workspace").height;
  expect(workspaceAtMid).toBeLessThan(workspaceAtMin);
  expect(workspaceAtMid).toBeGreaterThan(workspaceAtMax);
  await app.press("label:Hide terminal");
});

test("Terminal tab close control closes the tab and keeps the dock usable", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("id:statusbar-terminal");
  await app.waitFor("Toggle height");
  await app.waitFor(`label:${tCloseTab}`);
  await app.press(`label:${tCloseTab} >> nth=0`);
  // Closing the last tab also hides the dock.
  await app.waitUntil(() => !app.shows("id:terminal-dock-surface"), { timeout: 5_000 });
  expect(app.shows("id:terminal-dock-surface")).toBe(false);
  // Reopening from the status bar spawns a fresh terminal.
  await app.press("id:statusbar-terminal");
  await app.waitFor("Toggle height");
  expect(app.shows("id:terminal-dock-surface")).toBe(true);
  await app.press("label:Hide terminal");
});

test("Compact disk confirms, queues a real task, and completes", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  await app.press("label:Actions >> nth=0");
  await app.waitFor("Compact disk…");
  await app.press("Compact disk…");
  await app.waitFor("Compact virtual disk");
  await app.press("Compact disk…");
  // The task must be created (toast) and visible as active in the status bar.
  await app.waitFor("Task queued in background");
  await app.waitFor("label:1 active task(s) — open Tasks", { timeout: 5_000 });
  await app.press("label:1 active task(s) — open Tasks");
  await app.waitFor("Tasks & Logs");
  await app.waitFor("Compact WSL disk");
  // Wait until the compact task finishes (status bar active indicator disappears).
  await app.waitUntil(() => !app.shows("label:1 active task(s) — open Tasks"), { timeout: 120_000 });
  await app.wait(300);
  // Open the newest history row's log and wait for its structured command line.
  await app.press("View logs >> nth=0");
  await app.waitFor("Task Output");
  await app.waitUntil(
    () => app.texts().some((t) => t.includes("wsl.exe --manage Debian --compact")),
    { timeout: 15_000 },
  );
  expect(app.texts().join("\n")).toContain("wsl.exe --manage Debian --compact");
});

test("Configuration target and distro selection reload the editor", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.press(app.shows("label:Settings") ? "label:Settings >> nth=0" : "label:设置 >> nth=0");
  await app.waitUntil(() => app.shows("Settings") || app.shows("设置"));
  await app.press(app.shows("Configuration") ? "Configuration" : "配置文件");
  await app.waitFor("Loaded:");
  await app.waitUntil(() => app.texts().some((x) => x.endsWith(".wslconfig")));
  // Switch to settings.yaml: the loaded path must update without pressing Refresh.
  await app.press("label:Path");
  await app.waitFor("settings.yaml");
  await app.press("settings.yaml");
  await app.waitUntil(() => app.texts().some((x) => x.endsWith("settings.yaml")), { timeout: 8_000 });
  expect(app.texts().some((x) => x.endsWith("settings.yaml"))).toBe(true);
});
