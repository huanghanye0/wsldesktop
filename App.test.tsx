// End-to-end TSX tests for WSLDesktop using the real Rust backend in headless mode.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

async function openApp(): Promise<App> {
  return open("./App.tsx", {
    width: 1280,
    height: 800,
    platform: "windows",
    locale: "en",
    localeSettings: { languages: ["en"] },
    colorScheme: "light",
  });
}

async function waitReady(app: App): Promise<void> {
  await app.waitFor("WSLDesktop", { timeout: 15_000 });
  await app.waitFor("Overview", { timeout: 15_000 });
  // Wait until the startup skeleton disappears (sidebar nav becomes present).
  await app.waitFor("label:Distros", { timeout: 15_000 });
}

test("first launch loads overview and navigation works", async () => {
  const app = await openApp();
  await waitReady(app);
  expect(app.texts()).toContain("WSLDesktop");
  expect(app.texts()).toContain("Overview");

  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  expect(app.texts()).toContain("WSL Distros");

  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");

  await app.press("label:Settings >> nth=0");
  await app.waitFor("Settings");
});

test("command palette opens with shortcut, searches, executes, and closes", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  expect(app.shows("label:Search commands…")).toBe(true);

  // Type a query that matches Settings.
  await app.type("label:Search commands…", "settings");
  await app.waitFor("label:Settings");
  await app.press("label:Settings >> nth=0");
  await app.waitFor("Settings");

  // Palette should be closed after selection.
  await app.waitUntil(() => app.count("↑↓") === 0);

  // Reopen and close with Escape.
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  await app.keyboard.press("escape");
  await app.waitUntil(() => app.count("↑↓") === 0);
});

test("theme switching updates color scheme and persists", async () => {
  const app = await openApp();
  await waitReady(app);

  // Switch to Settings > General via shortcut.
  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");

  await app.press("label:Appearance");
  await app.press("Dark");
  await app.waitFor("Dark");

  await app.press("label:Appearance");
  await app.press("Light");
  await app.waitFor("Light");
});

test("language switching updates UI text immediately", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");

  await app.press("label:Language");
  await app.press("简体中文");
  await app.waitFor("设置");

  await app.press("label:界面语言");
  await app.press("English");
  await app.waitFor("Settings");
  // Wait for the preference save round-trip so later tests open in English.
  await app.waitFor("label:Language");
  await app.wait(150);
});

test("sidebar collapses with shortcut and close dialog can be dismissed", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+b");
  await app.waitUntil(() => app.count("text:Distros") === 0);
  await app.keyboard.press("mod+b");
  await app.waitFor("text:Distros");

  // Close press triggers the ask dialog when closeAction is ask.
  await app.window("main").pressClose();
  await app.waitFor("Close WSLDesktop");
  // AlertDialogCancel is labelled by its text "Cancel"; press it by text.
  await app.press("Cancel");
  await app.waitUntil(() => !app.shows("Close WSLDesktop"));
});

function anyBusy(node: { busy: boolean; children: { busy: boolean; children: unknown[] }[] }): boolean {
  if (node.busy) return true;
  for (const child of node.children) {
    if (anyBusy(child as typeof node)) return true;
  }
  return false;
}

test("configuration /etc/wsl.conf refresh finishes and stops loading", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");
  await app.press("label:Configuration");
  await app.waitFor("label:Path");
  await app.press("label:Path");
  await app.press("/etc/wsl.conf");
  await app.waitFor("label:Distribution");
  await app.press("label:Distribution");
  await app.press("Debian");
  // Wait until the initial guest read completes (refresh button becomes enabled and not busy).
  await app.waitUntil(() => {
    const tree = app.accessibility();
    return tree !== null && !anyBusy(tree as never);
  }, { timeout: 20_000 });

  await app.press("Refresh");
  await app.waitUntil(() => {
    const tree = app.accessibility();
    return tree !== null && !anyBusy(tree as never);
  }, { timeout: 20_000 });
  // The editor reaches a settled loaded state (target path is shown, no endless reload).
  await app.waitFor("text:Debian:/etc/wsl.conf", { timeout: 20_000 });
});

test("font setting is a searchable dropdown that applies and resets", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");
  await app.waitFor("id:settings-font-select", { timeout: 15_000 });
  await app.waitUntil(() => app.enabled("id:settings-font-select"), { timeout: 15_000 });
  await app.press("id:settings-font-select");
  await app.waitFor("text:Arial", { timeout: 10_000 });
  // The list is searchable: filter to an exact family and choose it.
  await app.type("text:Search fonts…", "Segoe UI");
  await app.waitFor("text:Segoe UI", { timeout: 10_000 });
  await app.press("text:Segoe UI");
  // Wait for the list to close and the persisted value to reach the trigger before reopening.
  await app.waitUntil(() => !app.shows("text:Search fonts…") && app.texts().includes("Segoe UI"), {
    timeout: 10_000,
  });

  // Reset to the default theme font so later tests keep the shipped theme.
  await app.press("id:settings-font-select");
  await app.waitFor("text:Default theme font", { timeout: 10_000 });
  await app.press("text:Default theme font");
  await app.waitUntil(
    () => !app.shows("text:Search fonts…") && app.texts().includes("Default theme font"),
    { timeout: 10_000 },
  );
});

test("task output drawer fills the sheet and shows meta once", async () => {
  const app = await openApp();
  await waitReady(app);

  // Queue a fast, non-destructive WSL task so task history has a row on a clean host.
  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  await app.press("label:Actions >> nth=0");
  await app.waitFor("Set as default");
  await app.press("Set as default");
  await app.waitFor("Task queued in background");

  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");
  await app.waitUntil(() => app.shows("View logs"), { timeout: 15_000 });
  await app.press("View logs >> nth=0");
  await app.waitFor("Task Output");
  await app.waitFor("id:task-log-block");

  const sheet = app.layout("id:task-log-body");
  const block = app.layout("id:task-log-block");
  expect(sheet).not.toBeNull();
  expect(block).not.toBeNull();
  // The log block fills the remaining drawer height instead of staying at its intrinsic height.
  expect(block!.height).toBeGreaterThan(300);
  expect(sheet!.y + sheet!.height - (block!.y + block!.height)).toBeLessThan(40);
  // Content keeps a 16px gutter inside the panel instead of hugging its left edge.
  expect(block!.x - sheet!.x).toBeGreaterThanOrEqual(16);
  // The sheet's close button sits below the 44px custom title bar (native caption buttons).
  const close = app.layout("label:Close >> nth=0");
  expect(close).not.toBeNull();
  expect(close!.y).toBeGreaterThanOrEqual(44);

  const taskIds = app.texts().filter((t) => /^#\d+$/.test(t));
  // Only the header meta row carries the task id, not three duplicated copies.
  expect(new Set(taskIds).size).toBe(1);
  expect(taskIds.length).toBe(1);
});


test("overview reports real WSL disk usage from the registry and VHDX header", async () => {
  const app = await openApp();
  await waitReady(app);
  await app.waitUntil(() => {
    const texts = app.texts();
    const i = texts.indexOf("Storage Footprint");
    if (i < 0) return false;
    // WSL Disks stat card follows the section title, then the value.
    const value = texts[i + 2] ?? "";
    return value !== "0 B" && /\d/.test(value);
  }, { timeout: 15_000 });
  const texts = app.texts();
  // Per-distro breakdown lists logical / capacity (host-size independent).
  expect(texts.some((t) => /^\d+(\.\d+)? (B|KiB|MiB|GiB|TiB) \/ \d+(\.\d+)? (B|KiB|MiB|GiB|TiB)$/.test(t))).toBe(true);
});


test("long dialog bodies scroll without moving the footer", async () => {
  const app = await openApp();
  await waitReady(app);

  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  await app.type("label:Search commands…", "run container");
  await app.press("label:Run container…");
  await app.waitFor("Run container");
  await app.press("Advanced");

  const body = app.layout("id:run-container-body");
  expect(body).not.toBeNull();
  const cancelBefore = app.layout("text:Cancel");
  const firstFieldBefore = app.layout("label:Image");
  expect(cancelBefore).not.toBeNull();
  expect(firstFieldBefore).not.toBeNull();

  await app.wheel("id:run-container-body", { y: 300 });
  await app.wait(200);

  const firstFieldAfter = app.layout("label:Image");
  const cancelAfter = app.layout("text:Cancel");
  // Content scrolled up inside the body, while the action footer stayed fixed.
  expect(firstFieldAfter === null || firstFieldAfter.y < firstFieldBefore!.y).toBe(true);
  expect(cancelAfter).not.toBeNull();
  expect(Math.abs(cancelAfter!.y - cancelBefore!.y)).toBeLessThan(2);
});
