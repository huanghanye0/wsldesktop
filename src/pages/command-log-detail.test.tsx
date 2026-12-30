// Command log detail dialog loads captured output on demand from the backend.
import { expect, open, test } from "nsh/test";
import type { App } from "nsh/test";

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

test("command log detail loads captured output on demand", async () => {
  const app = await openApp();
  await app.waitUntil(() => app.shows("label:Tasks") || app.shows("label:任务"), { timeout: 15_000 });
  await app.press("label:Tasks >> nth=0");
  await app.waitFor("Tasks & Logs");
  await app.press("Command Log");
  await app.waitFor("Search commands or arguments…");
  await app.waitUntil(() => app.shows("Probe"), { timeout: 15_000 });
  // Some WSLC resource probes legitimately return empty output; select a WSL discovery probe,
  // which always captures stdout, so the detail dialog must show the loaded output block.
  await app.type("label:Search commands or arguments…", "wsl.exe");
  await app.waitUntil(() => !app.shows("wslc.exe"), { timeout: 5_000 });
  await app.press("Probe >> nth=0");
  await app.waitFor("Command Details");
  await app.waitUntil(() => app.shows("Standard output") || app.shows("Standard error"), {
    timeout: 8_000,
  });
  expect(app.shows("Command Details")).toBe(true);
  const texts = app.texts().join("\n");
  expect(texts).toContain("Arguments");
});
