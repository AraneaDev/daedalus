const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, start } = require("./fixture.cjs");

test("label fields omit absent data, preserve literal values and reject unknown tokens", async () => {
  const { expandLabel } = await import("../../../crates/daedalusd/src/server/web/workbench-labels.js");
  const values = { name: "a\x1b]2;\x07{branch}|b\u009c\u202e", branch: " \t" };
  assert.equal(expandLabel("git {branch}|{name}|tool", values), "a]2;{branch}|b · tool");
  for (const format of ["", "{branch}", "{name}|{unknown}", "{name", "name}", "\n"]) {
    assert.equal(expandLabel(format, values), null);
  }
  assert.equal(expandLabel("{name}", { name: "🐚".repeat(300) }), "🐚".repeat(256));
});

test("workspace, pane, tab and outer title formats apply together and reset", async (t) => {
  const { page, errors } = await start(t);
  await page.getByRole("button", { name: "Workspace settings", exact: true }).click();
  await page.click('[data-settings-section="preferences"]');
  await page.getByText("Labels and window title", { exact: true }).click();
  await page.fill("#label-workspace", "{branch}|{workspace}");
  await page.fill("#label-tab", "{status}|{role}");
  await page.fill("#label-pane", "{cwd}");
  await page.fill("#label-title", "{name}|{publisher}|{workspace}");
  await page.getByRole("button", { name: "Apply labels" }).click();
  assert.equal(await page.title(), "Agent · Fixture project");
  assert.equal(await page.textContent("#pane-caption"), "/fixture/project");
  assert.equal(await page.textContent(".workspace-row-name"), "main · Fixture project");
  const active = '#terminals [aria-current="true"]';
  assert.equal(await page.getAttribute(active, "data-id"), fixture.pane);
  assert.equal(await page.textContent(active + " .terminal-tab-name"), "Idle · Agent");
  await page.click("#label-reset");
  assert.equal(await page.title(), "Daedalus Workbench");
  assert.equal(await page.textContent(active + " .terminal-tab-name"), "Agent");
  assert.equal(await page.textContent(".workspace-row-name"), "Fixture project");
  assert.deepEqual(errors, []);
});
