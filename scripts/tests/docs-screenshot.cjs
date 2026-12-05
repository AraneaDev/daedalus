const { dirname, join, resolve } = require("node:path");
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
  try {
    await themeControl.evaluate(setThemePreference, { theme });
    await page.locator(`html[data-theme="${theme}"]`).waitFor({ state: "attached" });
    await page.setViewportSize(desktop);
    await page.evaluate(() => new Promise((ready) => requestAnimationFrame(() => requestAnimationFrame(ready))));
    await page.screenshot({ path: options.path });
  } finally {
    await themeControl.evaluate(setThemePreference, {
      ...previousTheme,
      theme: previousTheme.storedTheme || "system",
    });
    await page.setViewportSize(previousViewport);
  }
}

module.exports = { captureScreenshot, screenshotPath };
