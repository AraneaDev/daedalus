const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { join } = require("node:path");
const { test } = require("node:test");
const { row, start, userWorkspace } = require("./fixture.cjs");

function graphRows() {
  const sample = execFileSync("python3", [join(__dirname, "../branch_glyphs.py")], { encoding: "utf8" });
  return sample.trimEnd().split(/\r?\n/);
}

test("branch glyphs draw connected strokes without shifting markers or changing copied text", async (t) => {
  const lines = graphRows();
  const { page, errors } = await start(t, userWorkspace, async (_, state) => {
    state.copyRows = ["", ...lines].map((line, i) => row(line, i, 12 + i));
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  const graph = page.locator("#screen .terminal-row").nth(1);
  await graph.filter({ hasText: lines[0] }).waitFor();
  const { copied, cell, startColumn, endColumn, drift } = await graph.evaluate((line) => {
    function markers(node) {
      const range = new Range();
      const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
      const positions = [];
      while (walker.nextNode()) {
        const text = walker.currentNode;
        for (let i = 0; i < text.length; i++) {
          if (text.data[i] !== "|") continue;
          range.setStart(text, i);
          range.setEnd(text, i + 1);
          positions.push(range.getBoundingClientRect().left - node.getBoundingClientRect().left);
        }
      }
      return positions;
    }
    const [start, end] = markers(line);
    const [left, right] = markers(line.nextElementSibling);
    const cell = (right - left) / 63;
    const selection = getSelection();
    selection.selectAllChildren(line);
    const clipboardData = new DataTransfer();
    line.dispatchEvent(new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData }));
    selection.removeAllRanges();
    return { copied: clipboardData.getData("text/plain"), cell, drift: end - right,
      startColumn: Math.round(start / cell), endColumn: Math.round(end / cell) };
  });
  assert.equal(copied, lines[0]);
  assert.equal(endColumn - startColumn, 63);
  assert.ok(Math.abs(drift) <= 1, "marker drift in CSS pixels: " + drift);
  // Inspect actual ink. A missing-glyph rectangle has two edge strokes here.
  const png = await graph.screenshot();
  const strokes = await page.evaluate(async ({ png, cell }) => {
    const bytes = Uint8Array.from(atob(png), (ch) => ch.charCodeAt(0));
    const image = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const canvas = document.createElement("canvas");
    canvas.width = image.width;
    canvas.height = image.height;
    const ctx = canvas.getContext("2d");
    ctx.drawImage(image, 0, 0);
    const background = ctx.getImageData(0, 0, 1, 1).data[0];
    const ink = (x, y) => Math.abs(ctx.getImageData(Math.floor(x), y, 1, 1).data[0] - background) > 60;
    return Array.from({ length: image.height }, (_, y) => ink(cell * 1.5, y));
  }, { png: png.toString("base64"), cell });
  assert.ok(strokes.slice(0, 5).every((v) => !v) && strokes.slice(-5).every((v) => !v));
  assert.ok(strokes.slice(5, -5).some(Boolean));
  assert.deepEqual(errors, []);
});

test("branch cells preserve compatible font ink and tolerate unavailable canvas probes", async (t) => {
  const { page, errors } = await start(t);
  const results = await page.evaluate(async () => {
    const results = [];
    for (const mode of ["compatible", "unavailable", "blocked"]) {
      // Give each probe its own font cache without changing any installed font.
      const { drawBranch } = await import("/workbench-terminal-branches.js?probe=" + mode);
      const original = HTMLCanvasElement.prototype.getContext;
      const part = document.createElement("span");
      part.textContent = "\uf5d1";
      try {
        HTMLCanvasElement.prototype.getContext = () => mode === "unavailable" ? null : {
          measureText() { return { width: 18 }; },
          clearRect() {},
          fillText(char) { this.char = char; },
          getImageData() {
            if (mode === "blocked") throw new DOMException("Readback blocked", "SecurityError");
            return { data: new Uint8ClampedArray([0, 0, 0, this.char === "\uf5d1" ? 255 : 0]) };
          },
        };
        drawBranch(part, { text: part.textContent, flags: new Set() });
      } finally {
        HTMLCanvasElement.prototype.getContext = original;
      }
      results.push([part.textContent, part.classList.contains("terminal-branch"), part.querySelectorAll("svg").length]);
    }
    return results;
  });
  assert.deepEqual(results, [["\uf5d1", false, 0], ["\uf5d1", true, 1], ["\uf5d1", true, 1]]);
  assert.deepEqual(errors, []);
});

for (const scale of [1.25, 2]) {
  test("branch joins stay continuous at device scale " + scale, async (t) => {
    const lines = graphRows();
    const { page, errors } = await start(t, userWorkspace, async (_, state) => {
      state.copyRows = ["", ...lines].map((line, i) => row(line, i, 12 + i));
    }, { deviceScaleFactor: scale });
    await page.setViewportSize({ width: 1440, height: 900 });
    const output = page.locator("#screen .terminal-row");
    await output.last().filter({ hasText: lines.at(-1) }).waitFor();
    const { x, y, w, h, drift } = await output.evaluateAll((rows) => {
      const row = rows.at(-3).getBoundingClientRect();
      const last = rows[1].lastElementChild.getBoundingClientRect();
      const reference = rows[2].firstElementChild.getBoundingClientRect();
      const range = document.createRange();
      const text = rows[2].firstElementChild.firstChild;
      range.setStart(text, 63);
      range.setEnd(text, 64);
      const w = (range.getBoundingClientRect().left - reference.left) / 63;
      return { x: row.left, y: row.top, w, h: row.height, drift: last.left - reference.left - 63 * w };
    });
    const clip = { x: Math.floor(x), y: Math.floor(y), width: Math.ceil(7 * w + 2), height: Math.ceil(3 * h + 2) };
    const png = await page.screenshot({ clip });
    const { gaps, spill } = await page.evaluate(async ({ png, scale, x, y, w, h }) => {
      const bytes = Uint8Array.from(atob(png), (ch) => ch.charCodeAt(0));
      const image = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
      const canvas = document.createElement("canvas");
      canvas.width = image.width;
      canvas.height = image.height;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(image, 0, 0);
      const data = ctx.getImageData(0, 0, image.width, image.height).data;
      const gaps = [];
      const px = (col) => Math.floor((x + w * col) * scale);
      const py = (row) => Math.floor((y + h * row) * scale);
      function hasInk(i, j) {
        return Math.abs(data[4 * (j * image.width + i)] - data[0]) > 75;
      }
      for (const row of [0.5, 2.5]) {
        for (let i = px(2); i < px(5); i++) {
          if (row === 2.5 && i >= px(3.1) && i < px(3.9)) continue; // Hollow node.
          if (![-2, -1, 0, 1, 2].some((d) => hasInk(i, py(row) + d))) gaps.push([i, py(row)]);
        }
      }
      for (const col of [1.5, 5.5]) {
        for (let j = py(0.85); j < py(2.15); j++) {
          if (![-2, -1, 0, 1, 2].some((d) => hasInk(px(col) + d, j))) gaps.push([px(col), j]);
        }
      }
      // The centre nodes point at an empty cell. Their strokes stop at
      // the row boundaries even though the path extends past its viewBox.
      const spill = [];
      for (let j = py(1) + 1; j < py(2) - 1; j++) {
        for (let i = px(3); i < px(4); i++) {
          if (hasInk(i, j)) spill.push([i, j]);
        }
      }
      return { gaps, spill };
    }, { png: png.toString("base64"), scale, x: x - clip.x, y: y - clip.y, w, h });
    assert.deepEqual(gaps, []);
    assert.deepEqual(spill, []);
    assert.ok(Math.abs(drift) < 0.05, "marker drift in CSS pixels: " + drift);
    assert.deepEqual(errors, []);
  });
}
