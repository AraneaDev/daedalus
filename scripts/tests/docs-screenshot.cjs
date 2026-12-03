const { join } = require("node:path");
const { browser } = require("../data/docs-screenshots.json");

function screenshotPath(name) {
  const docs = process.env.DAEDALUS_DOCS_CAPTURE_DIR;
  if (docs && Object.hasOwn(browser, name)) return join(docs, browser[name]);
  const showcase = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  return showcase ? join(showcase, name) : undefined;
}

module.exports = { screenshotPath };
