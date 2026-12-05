const assert = require("node:assert/strict");

async function suppressBackgroundWorkspacePoll(page) {
  await page.addInitScript(() => {
    // Leave terminal polling active while a test reserves a workspace reply for preflight.
    const schedule = window.setInterval;
    window.setInterval = (callback, delay, ...args) =>
      delay === 1250 ? null : schedule(callback, delay, ...args);
  });
}

async function assertDialogActionsVisible(dialog, expected) {
  const actions = dialog.locator(".dialog-actions button");
  assert.equal(await actions.count(), expected);
  assert(await actions.evaluateAll((buttons) => buttons.every((button) => {
    const { x, y, width, height } = button.getBoundingClientRect();
    const dialog = button.closest("dialog").getBoundingClientRect();
    return x >= dialog.left && x + width <= dialog.right && y >= dialog.top && y + height <= dialog.bottom &&
      button.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  })), "all dialog actions are visible and reachable");
}

async function selectTerminalRange(page, surface, start, end, reverse = false) {
  await page.locator(surface).evaluate((output, { start, end, reverse }) => {
    const boundary = ([index, offset]) => {
      const walker = document.createTreeWalker(output.children[index], NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        if (offset <= node.length) return [node, offset];
        offset -= node.length;
      }
      throw new Error("The terminal selection fixture has an invalid offset.");
    };
    const first = boundary(start);
    const last = boundary(end);
    getSelection().setBaseAndExtent(...(reverse ? [...last, ...first] : [...first, ...last]));
  }, { start, end, reverse });
}

module.exports = { assertDialogActionsVisible, selectTerminalRange, suppressBackgroundWorkspacePoll };
