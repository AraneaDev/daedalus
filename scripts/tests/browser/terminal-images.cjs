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

const { placement, animation, samples, loading_samples } = require("../../../crates/daedalus-vt/tests/graphics.json");

test("graphics_animation_lifetime seeks through finite, paused and zero-duration frames", async () => {
  const { animationFrame, terminalImageBudget } = await import("../../../crates/daedalusd/src/server/web/workbench-terminal-render.js");
  for (const [time, index, deadline] of samples) {
    assert.deepEqual(animationFrame(animation, time), [index, deadline]);
  }
  assert.deepEqual(animationFrame({ ...animation, loops: 0 }, 250), [0, 300]);
  assert.deepEqual(animationFrame({ ...animation, current: 1 }, 250), [0, null]);
  assert.deepEqual(animationFrame({ ...animation, playing: false, current: 1 }, 125), [1, null]);
  const frames = animation.frames.map((frame) => ({ ...frame, duration_ms: 0 }));
  assert.deepEqual(animationFrame({ ...animation, frames }, 50), [0, null]);
  frames[1].duration_ms = 75;
  assert.deepEqual(animationFrame({ ...animation, frames }, 50), [1, null]);
  for (const invalid of [{ loading: 1 }, { current: 2 }, { frames: Array(65).fill(frames[0]) },
    { frames: [frames[0], { ...frames[1], png }] }, { frames: [frames[0], { ...frames[1], duration_ms: -1 }] }]) {
    assert.equal(terminalImageBudget()({ ...withImage, images: [{ ...placement, animation: { ...animation, ...invalid } }] }), 0);
  }
});

test("graphics_transfer_bounds clips offset placements and orders layers across both splits", async (t) => {
  const line = row("abcde", 1, 13);
  line.cells[0].bg = { Indexed: 4 };
  line.images = [placement, ...[-1, -1073741825, -1073741824].map((z) => ({ ...placement, z }))];
  const { page, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [snapshot.rows_data[0], line, ...snapshot.rows_data.slice(2)];
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Split terminals", exact: true }).click();
  for (const selector of ["#screen", "#split-terminals .split-pane pre"]) {
    const canvas = page.locator(selector + " canvas[width='2']").first();
    await canvas.waitFor();
    for (const size of [14, 18]) {
      const result = await canvas.evaluate((node, size) => {
        const row = node.closest(".terminal-row");
        row.style.fontSize = size + "px";
        const line = row.getBoundingClientRect();
        const cell = row.firstElementChild.getBoundingClientRect().width;
        const clip = node.parentElement.getBoundingClientRect();
        const box = node.getBoundingClientRect();
        const layers = [...row.querySelectorAll(".terminal-image")].map((image) => Number(getComputedStyle(image).zIndex));
        layers.push(Number(getComputedStyle(row.firstElementChild, "::before").zIndex));
        return { layers, offsets: [box.left - line.left - 2 * cell, box.top - line.top + line.height,
          4 * cell - box.width, 2 * line.height - box.height, clip.width - 3 * cell, clip.height - line.height].map((value) => Math.round(value) + 0) };
      }, size);
      assert.deepEqual(result, { layers: [1, -1, -4, -2, -3], offsets: [2, 3, 2, 3, 0, 0] });
    }
  }
  assert.deepEqual(errors, []);
});

test("graphics_animation_lifetime stops while hidden, seeks on reveal and cancels on deletion", async (t) => {
  const { page, state, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [snapshot.rows_data[0], { ...withImage, images: [{ ...placement, animation: { ...animation, loops: 0 } }] }];
    await page.addInitScript(() => {
      window.time = 0;
      performance.now = () => window.time;
    });
  });
  const canvas = page.locator("#screen canvas[width='2']");
  await canvas.waitFor();
  const pixel = () => canvas.evaluate((node) => [...node.getContext("2d").getImageData(1, 0, 1, 1).data]);
  assert.deepEqual(await pixel(), [0, 255, 0, 255]);
  await canvas.evaluate((node) => {
    window.clip = node.parentElement;
    window.clip.style.display = "none";
  });
  await page.waitForFunction(() => window.clip.timer === null);
  await page.evaluate(() => {
    window.time = 305;
    window.clip.style.display = "";
  });
  await page.waitForFunction(() => window.clip.timer != null && window.clip.index === 1);
  await page.waitForFunction(() => window.clip.firstElementChild.getContext("2d").getImageData(1, 0, 1, 1).data[2] === 128);
  assert.deepEqual(await pixel(), [0, 127, 128, 255]);
  state.sendDelta = true;
  await canvas.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => window.clip.timer), null);
  assert.deepEqual(errors, []);
});

test("graphics_animation_lifetime drops playback on disconnect and restores a fresh snapshot", async (t) => {
  const { page, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = [snapshot.rows_data[0], { ...withImage, images: [{ ...placement, animation: { ...animation, loops: 0 } }] }];
  });
  const canvas = page.locator("#screen canvas[width='2']");
  await canvas.waitFor();
  await canvas.evaluate((node) => { window.clip = node.parentElement; });
  const updates = "**/api/v2/actions/terminal.updates";
  await page.route(updates, (route) => route.abort());
  await canvas.waitFor({ state: "detached" });
  assert.equal(await page.evaluate(() => window.clip.timer), null);
  assert.match(await page.locator("#screen").textContent(), /Image text/);
  await page.unroute(updates);
  await canvas.waitFor();
  assert.deepEqual(errors, []);
});

test("graphics_animation_lifetime slow decoding still paints fast loops and later static images", async (t) => {
  const fast = { ...animation, loops: 0, frames: animation.frames.map((frame) => ({ ...frame, duration_ms: 4 })) };
  const { page, errors } = await start(t, userWorkspace, async (page, state) => {
    // The first static decode holds the queue while the visible loop starts.
    state.copyRows = [snapshot.rows_data[0], { ...withImage, images: [image, { ...placement, animation: fast }, image] }];
    await page.addInitScript(() => {
      const decode = window.createImageBitmap.bind(window);
      window.createImageBitmap = async (blob) => {
        await new Promise((resolve) => setTimeout(resolve, 100));
        return decode(blob);
      };
    });
  });
  const canvases = page.locator("#screen canvas");
  await canvases.nth(1).waitFor();
  await page.waitForFunction(() => {
    const canvases = document.querySelectorAll("#screen canvas");
    return canvases[1]?.width === 2 && canvases[2]?.width === 1;
  });
  assert.deepEqual(await canvases.evaluateAll((nodes) =>
    nodes.map((node) => node.getContext("2d").getImageData(0, 0, 1, 1).data[0])), [255, 255, 255]);
  assert.deepEqual(errors, []);
});

test("graphics_animation_lifetime late attachment seeks to the daemon clock and leaves finished loops idle", async (t) => {
  const { page, errors } = await start(t, userWorkspace, async (page, state) => {
    const images = [50, 250].map((elapsed_ms, id) => ({
      ...placement, id, animation: { ...animation, elapsed_ms },
    }));
    state.copyRows = [snapshot.rows_data[0], { ...withImage, images }];
    await page.addInitScript(() => { performance.now = () => 0; });
  });
  const canvases = page.locator("#screen canvas[width='2']");
  await canvases.nth(1).waitFor();
  assert.deepEqual(await canvases.evaluateAll((nodes) => nodes.map((node) => [
    node.getContext("2d").getImageData(1, 0, 1, 1).data[2],
    node.parentElement.timer != null,
  ])), [[128, true], [128, false]]);
  assert.deepEqual(errors, []);
});

const loading = { ...animation, loops: 0, loading: true,
  frames: animation.frames.map((frame) => ({ ...frame, duration_ms: 100 })) };

test("graphics_loading waits for incoming frames without looping", async () => {
  const { animationFrame } = await import("../../../crates/daedalusd/src/server/web/workbench-terminal-render.js");
  for (const [time, index, deadline] of loading_samples) {
    assert.deepEqual(animationFrame(loading, time), [index, deadline]);
  }
  assert.deepEqual(animationFrame({ ...loading, current: 1 }, 200), [1, null]);
  assert.deepEqual(animationFrame({ ...loading, loading: false }, 200), [0, 300]);
  assert.deepEqual(animationFrame({ ...loading, playing: false }, 200), [0, null]);
});

test("graphics_loading reconnects after waiting and resumes once on a late frame", async (t) => {
  const rows = (animation) => [snapshot.rows_data[0], { ...withImage, images: [{ ...placement, animation }] }];
  const { page, state, errors } = await start(t, userWorkspace, async (page, state) => {
    state.copyRows = rows(loading);
    await page.addInitScript(() => {
      window.time = 0;
      performance.now = () => window.time;
    });
  });
  const canvas = page.locator("#screen canvas[width='2']");
  await canvas.waitFor();
  await canvas.evaluate((node) => {
    window.clip = node.parentElement;
    window.clip.style.display = "none";
  });
  await page.waitForFunction(() => window.clip.timer === null);
  await page.evaluate(() => {
    window.time = 900;
    window.clip.style.display = "";
  });
  await page.waitForFunction(() => window.clip.index === 1 && window.clip.timer === null);
  const updates = "**/api/v2/actions/terminal.updates";
  await page.route(updates, (route) => route.abort());
  await canvas.waitFor({ state: "detached" });
  state.copyRows = rows({ ...loading, revision: loading.revision + 1, elapsed_ms: 200,
    frames: [...loading.frames, loading.frames[0]] });
  await page.unroute(updates);
  await canvas.waitFor();
  assert.deepEqual(await canvas.evaluate((node) => [
    window.clip.timer, node.parentElement.index, node.parentElement.timer,
    document.querySelectorAll("#screen terminal-animation").length,
  ]), [null, 2, null, 1]);
  state.sendDelta = true;
  await canvas.waitFor({ state: "detached" });
  assert.deepEqual(errors, []);
});
