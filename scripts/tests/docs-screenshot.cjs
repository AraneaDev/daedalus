const { dirname, join, resolve } = require("node:path");
const { browser } = require("../data/docs-screenshots.json");
const desktop = { width: 2560, height: 1440 };

function screenshotPath(name) {
  const docs = process.env.DAEDALUS_DOCS_CAPTURE_DIR;
  if (docs && Object.hasOwn(browser, name)) return join(docs, browser[name]);
  const showcase = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  return showcase ? join(showcase, name) : undefined;
}

async function captureScreenshot(page, target, options) {
  const docs = process.env.DAEDALUS_DOCS_CAPTURE_DIR;
  if (!docs || resolve(dirname(options.path)) !== resolve(docs)) {
    await target.screenshot(options);
    return;
  }

  const previous = page.viewportSize();
  await page.setViewportSize(desktop);
  try {
    await page.evaluate(() => new Promise((ready) => requestAnimationFrame(() => requestAnimationFrame(ready))));
    await page.screenshot({ path: options.path });
  } finally {
    await page.setViewportSize(previous);
  }
}

module.exports = { captureScreenshot, screenshotPath };
