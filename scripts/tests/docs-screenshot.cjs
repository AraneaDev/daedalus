const { writeFile } = require("node:fs/promises");
const { basename, dirname, join, resolve } = require("node:path");
const { browser } = require("../data/docs-screenshots.json");
const desktop = { width: 2560, height: 1440 };

function screenshotPath(name) {
  const docs = process.env.DAEDALUS_DOCS_CAPTURE_DIR;
  if (docs && Object.hasOwn(browser, name)) return join(docs, browser[name]);
  const showcase = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  return showcase ? join(showcase, name) : undefined;
}

function setThemePreference(control, { theme, selection = theme, storedTheme }) {
  control.value = theme;
  control.dispatchEvent(new Event("change", { bubbles: true }));
  control.value = selection;
  if (storedTheme === null) localStorage.removeItem("daedalus.theme");
  else if (storedTheme !== undefined) localStorage.setItem("daedalus.theme", storedTheme);
}

async function captureScreenshot(page, target, options, theme = "dark") {
  const docs = process.env.DAEDALUS_DOCS_CAPTURE_DIR;
  if (!docs || resolve(dirname(options.path)) !== resolve(docs)) {
    await target.screenshot(options);
    return;
  }

  const previousViewport = page.viewportSize();
  const themeControl = page.locator("#preference-theme");
  const previousTheme = await themeControl.evaluate((control) => ({
    storedTheme: localStorage.getItem("daedalus.theme"),
    selection: control.value,
  }));
  // Render the board wide enough for all three columns. Dialogs need less space.
  const scale = basename(options.path).startsWith("browser-agent-board-") ? 1.6 : 2;
  const viewport = { width: desktop.width / scale, height: desktop.height / scale };
  const session = await page.context().newCDPSession(page);
  try {
    await themeControl.evaluate(setThemePreference, { theme });
    await page.locator(`html[data-theme="${theme}"]`).waitFor({ state: "attached" });
    await page.setViewportSize(viewport);
    await session.send("Emulation.setDeviceMetricsOverride", {
      ...viewport, deviceScaleFactor: scale, mobile: false,
    });
    await page.evaluate(() => new Promise((ready) => requestAnimationFrame(() => requestAnimationFrame(ready))));
    const { data } = await session.send("Page.captureScreenshot", { format: "png" });
    await writeFile(options.path, data, "base64");
  } finally {
    await session.detach();
    await themeControl.evaluate(setThemePreference, {
      ...previousTheme,
      theme: previousTheme.storedTheme || "system",
    });
    await page.setViewportSize(previousViewport);
  }
}

module.exports = { captureScreenshot, screenshotPath };
