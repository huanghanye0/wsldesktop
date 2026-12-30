// Visual acceptance screenshots on the Windows development host.
// Run with: nsh test --target windows --headless src/pages/screenshots.test.tsx
import { open, test } from "nsh/test";
import type { App } from "nsh/test";

async function openApp(width: number, height: number, colorScheme: "light" | "dark"): Promise<App> {
  return open("../../App.tsx", {
    width,
    height,
    platform: "windows",
    locale: "en",
    colorScheme,
  });
}

async function waitReady(app: App): Promise<void> {
  await app.waitUntil(() => app.shows("label:Distros") || app.shows("label:发行版"), { timeout: 20_000 });
  // Wait until the startup skeleton is gone and content is laid out.
  await app.waitFor("WSLDesktop", { timeout: 20_000 });
}

// Captures a screenshot on a real target; returns false when running headless (no rendering surface).
async function shot(app: App, path: string): Promise<boolean> {
  try {
    await app.screenshot(path);
    return true;
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    if (message.includes("real platform")) return false;
    throw err;
  }
}

async function ensureEnglish(app: App): Promise<void> {
  // The Windows target follows the host locale; switch the UI to English for deterministic screenshots.
  if (app.shows("label:Distros")) return;
  await app.keyboard.press("mod+,");
  await app.waitUntil(() => app.shows("label:界面语言") || app.shows("label:Language"), { timeout: 10_000 });
  if (!app.shows("label:Language")) {
    await app.press("label:界面语言");
    await app.press("English");
    await app.waitFor("label:Language");
  }
  await app.keyboard.press("mod+1");
  await app.waitUntil(() => app.shows("label:Distros"), { timeout: 10_000 });
}

test("capture 1280x800 light and dark screens", async () => {
  const app = await openApp(1280, 800, "light");
  await waitReady(app);
  await ensureEnglish(app);
  if (!(await shot(app, "screenshots/01-overview-light-1280.png"))) return;

  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  if (!(await shot(app, "screenshots/02-distros-light-1280.png"))) return;

  await app.press("Debian");
  await app.waitFor("Default UID");
  if (!(await shot(app, "screenshots/03-distro-detail-light-1280.png"))) return;

  await app.press("label:WSLC >> nth=0");
  await app.waitFor("WSLC Containers");
  if (!(await shot(app, "screenshots/04-wslc-light-1280.png"))) return;

  // Trigger a quick, non-destructive action so the Tasks page shows a real history row and log.
  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  await app.press("label:Actions >> nth=0");
  await app.waitFor("Set as default");
  await app.press("Set as default");
  await app.wait(1200);
  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");
  await app.waitUntil(() => app.shows("View logs"), { timeout: 10_000 });
  await app.press("View logs >> nth=0");
  await app.waitFor("Task Output");
  await app.wait(300);
  if (!(await shot(app, "screenshots/05-tasks-light-1280.png"))) return;
  await app.keyboard.press("escape");
  await app.waitUntil(() => !app.shows("Task Output"));

  await app.press("label:Settings >> nth=0");
  await app.waitFor("Settings");
  if (!(await shot(app, "screenshots/06-settings-light-1280.png"))) return;

  await app.press("Configuration");
  await app.waitFor(".wslconfig");
  if (!(await shot(app, "screenshots/07-config-light-1280.png"))) return;

  await app.press("About");
  await app.waitFor("License");
  if (!(await shot(app, "screenshots/15-about-light-1280.png"))) return;

  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  if (!(await shot(app, "screenshots/08-command-palette-light-1280.png"))) return;
  await app.keyboard.press("escape");

  await app.keyboard.press("mod+j");
  await app.waitFor("Toggle height");
  // Give ConPTY time to print the shell prompt, type a command, and capture the result.
  await app.wait(1500);
  await app.press("id:terminal-dock-surface");
  await app.wait(200);
  for (const ch of "echo WSLDesktop terminal ready") {
    if (ch === " ") await app.keyboard.press("space");
    else await app.keyboard.press(ch);
  }
  await app.keyboard.press("enter");
  await app.wait(600);
  if (!(await shot(app, "screenshots/09-terminal-dock-light-1280.png"))) return;

  await app.press("label:Fill workspace");
  await app.wait(400);
  if (!(await shot(app, "screenshots/16-terminal-maximized-light-1280.png"))) return;
  await app.press("label:Restore panel");
  await app.wait(200);
});

test("capture dark appearance at 1280x800", async () => {
  const app = await openApp(1280, 800, "dark");
  await waitReady(app);
  await ensureEnglish(app);
  // Switch the app's own theme preference to Dark (overrides persisted light/system settings).
  await app.keyboard.press("mod+,");
  await app.waitFor("Settings");
  await app.press("label:Appearance");
  await app.press("Dark");
  await app.waitFor("Dark");
  await app.keyboard.press("mod+1");
  await app.waitFor("Overview");
  if (!(await shot(app, "screenshots/10-overview-dark-1280.png"))) return;

  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  if (!(await shot(app, "screenshots/11-distros-dark-1280.png"))) return;

  await app.press("label:Settings >> nth=0");
  await app.waitFor("Settings");
  if (!(await shot(app, "screenshots/12-settings-dark-1280.png"))) return;

  // Restore light preference for subsequent runs.
  await app.press("label:Appearance");
  await app.press("Light");
  await app.waitFor("Light");
});

test("capture 960x620 minimum window size light", async () => {
  const app = await openApp(960, 620, "light");
  await waitReady(app);
  await ensureEnglish(app);
  if (!(await shot(app, "screenshots/13-overview-light-960.png"))) return;

  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  if (!(await shot(app, "screenshots/14-distros-light-960.png"))) return;
});
