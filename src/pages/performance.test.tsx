// Performance budget tests: theme switch must not rebuild the distros table.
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

test("theme switch keeps the distros list mounted within node budget", async () => {
  const app = await openApp();
  await app.waitFor("label:Distros", { timeout: 15_000 });
  await app.press("label:Distros >> nth=0");
  await app.waitFor("WSL Distros");
  const before = app.workCounts();
  await app.press("label:Switch appearance");
  await app.wait(50);
  const after = app.workCounts();
  // Theme switch updates the whole view tree's styles natively; the distros list keeps its rows
  // (only the title bar + active surfaces remount, staying far below a full 500-row table rebuild).
  const nodeDelta = after.mountItems - before.mountItems;
  expect(nodeDelta).toBeLessThanOrEqual(120);
});

test("opening the command palette stays within first-frame node budget", async () => {
  const app = await openApp();
  await app.waitFor("label:Distros", { timeout: 15_000 });
  const before = app.workCounts();
  await app.keyboard.press("mod+k");
  await app.waitFor("label:Search commands…");
  const after = app.workCounts();
  const nodeDelta = after.mountItems - before.mountItems;
  expect(nodeDelta).toBeLessThanOrEqual(800);
});
