const assert = require("node:assert/strict");
const { test } = require("node:test");
const { row, snapshot, start, userWorkspace } = require("./fixture.cjs");

// A red pixel above a blue pixel in a normalized RGBA PNG.
const png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAYAAACZgbYnAAAAEUlEQVR4nGP4z8AARAz//wMAEfgD/XUCLkgAAAAASUVORK5CYII=";
const image = { id: 1, col: 2, cols: 12, rows: 5, row_offset: 1, png };
const withImage = { ...row("Image text", 1, 13), images: [image] };

test("inline images clip at grid edges, follow cell metrics and preserve copied text in both panes", async (t) => {
  const { page, state, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [snapshot.rows_data[0], withImage, ...snapshot.rows_data.slice(2)];
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  for (const selector of ["#screen", "#split-terminals .split-pane pre"]) {
    const canvas = page.locator(selector + " canvas[width='1']");
    await canvas.waitFor();
    const copied = await canvas.evaluate((node) => {
      const row = node.closest(".terminal-row");
      const selection = getSelection();
      selection.selectAllChildren(row);
      const clipboardData = new DataTransfer();
      row.dispatchEvent(new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData }));
      selection.removeAllRanges();
      return clipboardData.getData("text/plain");
    });
    assert.equal(copied, "Image text");
    assert.deepEqual(await canvas.evaluate((node) =>
      [...node.getContext("2d").getImageData(0, 0, 1, 2).data]), [255, 0, 0, 255, 0, 0, 255, 255]);
    for (const fontSize of [14, 18]) {
      const layout = await canvas.evaluate((node, size) => {
        const row = node.closest(".terminal-row");
        row.style.fontSize = size + "px";
        const line = row.getBoundingClientRect();
        const cell = row.firstElementChild.getBoundingClientRect().width / row.textContent.length;
        const clip = node.parentElement.getBoundingClientRect();
        const box = node.getBoundingClientRect();
        const style = getComputedStyle(node.parentElement);
        return [style.overflow, style.pointerEvents, ...[(clip.left - line.left) / cell, clip.width / cell,
          clip.height / line.height, box.width / cell, box.height / line.height, (line.top - box.top) / line.height].map(Math.round)];
      }, fontSize);
      assert.deepEqual(layout, ["clip", "none", 2, 8, 3, 12, 5, 1]);
    }
  }
  await page.locator("#older-output").click();
  await page.locator("#screen canvas").waitFor({ state: "detached" });
  assert.equal(await page.locator("#split-terminals canvas").count(), 1);
  await page.locator("#live-output").click();
  await page.locator("#screen canvas[width='1']").waitFor();
  state.sendDelta = true;
  await page.locator("#screen canvas").waitFor({ state: "detached" });
  assert.deepEqual(errors, []);
});

test("a replacement snapshot retires a pending image without reviving stale pixels", async (t) => {
  const { page, state, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [snapshot.rows_data[0], withImage];
    await page.addInitScript(() => {
      const decode = window.createImageBitmap.bind(window);
      window.createImageBitmap = (blob) => new Promise((resolve) => {
        window.finishDecode = () => decode(blob).then(resolve);
      });
    });
  });
  await page.waitForFunction(() => window.finishDecode !== undefined);
  state.replace = true;
  await page.getByText("Recovered snapshot", { exact: false }).first().waitFor();
  await page.evaluate(() => window.finishDecode());
  assert.equal(await page.locator("#screen canvas").count(), 0);
  assert.deepEqual(errors, []);
});

test("terminal image admission bounds each pane and rejects unsafe dimensions before decode", async () => {
  const { terminalImageBudget } = await import("../../../crates/daedalusd/src/server/web/workbench-terminal-render.js");
  const sized = (width, height) => {
    const bytes = Buffer.from(png, "base64");
    bytes.writeUInt32BE(width, 16);
    bytes.writeUInt32BE(height, 20);
    return { ...image, png: bytes.toString("base64") };
  };
  const line = (...images) => ({ ...withImage, images });
  const admit = terminalImageBudget();
  for (const invalid of [{ png: "bad" }, { png: png + "A".repeat(2 ** 21) }, { cols: 513 },
    { row_offset: 5 }, { col: 10 }, sized(2049, 1), sized(1025, 1024)]) {
    assert.equal(admit(line({ ...image, ...invalid })), 0);
  }
  const large = sized(1024, 1024);
  assert.equal(admit(line(large, large, large)), 3);
  assert.equal(admit(line(large, image)), 1);
  assert.equal(admit(line(image)), 0);
  assert.equal(terminalImageBudget()(line(...Array(100).fill(image))), 64);
});
