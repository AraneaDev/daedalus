const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, poll, secondPane, start, userWorkspace } = require("./fixture.cjs");

const file = (name) => ({ name, kind: "file", size: 23 });
const folder = (relative, entries, next_offset = null) => ({ relative, entries, next_offset, fallback: false });

test("Files pages folders and previews bounded text and binary data as read-only content", async (t) => {
  const { page, calls, errors } = await start(t, userWorkspace, async (_, state) => {
    state.files = ({ action, relative, offset }) => {
      if (action === "files.preview") return relative.endsWith(".bin")
        ? { text: null, truncated: false, size: 23 }
        : { text: "<input>\nexample", truncated: true, size: 300000 };
      if (!relative) return folder("src", [
        { name: "test cases", kind: "directory", size: 0 },
        { name: "external", kind: "symlink", size: 0 },
        { name: "pipe", kind: "other", size: 0 },
      ]);
      return offset ? folder(relative, [file("data.bin")]) : folder(relative, [file("a.txt")], 200);
    };
  });
  await page.click("#toggle-files");
  await page.getByText("test cases", { exact: true }).waitFor();
  assert.equal(await page.locator("#files-list button:disabled").count(), 2);
  await page.getByText("test cases", { exact: true }).click();
  await page.getByText("a.txt", { exact: true }).click();
  await page.locator("#file-content").waitFor();
  assert.equal(await page.textContent("#file-content"), "<input>\nexample");
  assert.match(await page.textContent("#file-status"), /truncated/i);
  await page.click("#files-next");
  await page.getByText("data.bin", { exact: true }).click();
  await page.getByText(/Binary file/).waitFor();
  assert.equal(await page.textContent("#file-content"), "");
  await page.click("#files-previous");
  await page.getByText("a.txt", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  assert.equal(await page.isVisible("#review"), false);
  assert.equal(await page.evaluate(() => document.activeElement.id), "toggle-files");
  const reads = calls.filter(({ request }) => request.action.startsWith("files."));
  assert(reads.every(({ request_id, request }) => request_id === null &&
    request.workspace_id === fixture.workspace && request.pane_id === fixture.pane));
  assert.deepEqual(reads.map(({ request }) => [request.relative, request.offset]), [
    [null, 0], ["src/test cases", 0], ["src/test cases/a.txt", undefined],
    ["src/test cases", 200], ["src/test cases/data.bin", undefined], ["src/test cases", 0],
  ]);
  assert.deepEqual(errors, []);
});

test("Files follows pane and cwd changes and rejects delayed previews", async (t) => {
  let release;
  const { page, calls, errors, state } = await start(t, structuredClone(userWorkspace), async (_, state) => {
    state.files = ({ action, pane_id }) => {
      if (action === "files.list") return pane_id === fixture.pane
        ? folder("src", [file("old")]) : { ...folder("", [file("new")]), fallback: true };
      if (pane_id === fixture.pane) return new Promise((resolve) => {
        release = () => resolve({ text: "obsolete", size: 8, truncated: false });
      });
      return { text: "current", size: 7, truncated: false };
    };
  });
  await page.click("#toggle-files");
  await page.getByText("old", { exact: true }).click();
  await poll(() => release);
  await page.click('#terminals [data-id="' + secondPane + '"]');
  await page.locator("#files-fallback").waitFor();
  await page.getByText("new", { exact: true }).click();
  await page.locator("#file-content").waitFor();
  const reply = page.waitForResponse((response) => response.url().endsWith("/files.preview"));
  release();
  await (await reply).finished();
  await page.evaluate(() => window.refreshWorkspace());
  assert.equal(await page.textContent("#file-content"), "current");
  state.workspace.panes[1].cwd = "/outside";
  await page.evaluate(() => window.refreshWorkspace());
  await poll(() => calls.filter(({ request }) => request.action === "files.list").length === 3);
  assert.equal(await page.textContent("#file-content"), "");
  state.workspace.panes = [];
  await page.evaluate(() => window.refreshWorkspace());
  assert.equal(await page.getAttribute("#toggle-files", "aria-expanded"), "false");
  assert(await page.locator("#review").evaluate((drawer) => drawer.hidden));
  assert.deepEqual(errors, []);
});

test("Files clears an exited terminal and discards its pending preview even when its tab remains", async (t) => {
  let release;
  const { page, state, errors } = await start(t, structuredClone({ ...userWorkspace, panes: userWorkspace.panes.slice(0, 1) }), async (_, state) => {
    state.files = ({ action, relative }) => {
      if (action === "files.list") return folder("", [file("first.txt"), file("pending.txt")]);
      if (relative === "first.txt") return { text: "visible", size: 7, truncated: false };
      return new Promise((resolve) => {
        release = () => resolve({ text: "obsolete", size: 8, truncated: false });
      });
    };
  });
  await page.click("#toggle-files");
  await page.getByText("first.txt", { exact: true }).click();
  await page.locator("#file-content").waitFor();
  await page.getByText("pending.txt", { exact: true }).click();
  await poll(() => release);
  state.workspace.panes[0].status = { exited: { code: 0 } };
  await page.evaluate(() => window.refreshWorkspace(true));
  assert.equal(await page.isVisible("#review"), false);
  assert.equal(await page.isVisible("#toggle-files"), false);
  const reply = page.waitForResponse((response) => response.url().endsWith("/files.preview"));
  release();
  await (await reply).finished();
  await page.evaluate(() => window.refreshWorkspace());
  assert.equal(await page.textContent("#file-content"), "");
  assert.equal(await page.textContent("#file-status"), "");
  assert.deepEqual(errors, []);
});

test("Changes lists staged, unstaged and untracked paths and previews the selected revision", async (t) => {
  const { page, calls, errors } = await start(t, userWorkspace, async (_, state) => {
    state.files = () => folder("", []);
    state.changes = ({ action, section }) => {
      if (action === "changes.diff") return {
        text: section === "untracked" ? null : "+ <script>\n- removed\n", truncated: false, size: 23,
      };
      return { relative: "lib", branch: "feature", head: "da7a", revision: "r1", entries: [
        { path: "new name", old_path: "old name", index: "R", worktree: "M",
          staged: { added: 1, deleted: 0 }, unstaged: { added: 0, deleted: 2 } },
        { path: "merge.txt", conflicted: true, index: "U", worktree: "U" },
        { path: "data.bin", old_path: null, index: "?", worktree: "?", staged: null, unstaged: null },
      ] };
    };
  });
  await page.click("#toggle-files");
  await page.click("#changes-mode");
  await page.getByText("3 changed files", { exact: true }).waitFor();
  assert.match(await page.textContent("#files-path"), /lib.*feature/);
  const items = page.locator("#files-list button");
  assert.equal(await items.count(), 4);
  assert(await items.filter({ hasText: "Unresolved conflict" }).isDisabled());
  assert.match(await items.first().textContent(), /old name → new name.*Staged.*\+1/);
  await items.nth(1).click();
  await page.locator("#file-content").waitFor();
  assert.equal(await page.textContent("#file-content"), "+ <script>\n- removed\n");
  assert.equal(await page.locator("#file-content script").count(), 0);
  await items.last().click();
  await page.getByText(/Binary file/).waitFor();
  assert.equal(await page.textContent("#file-content"), "");
  await page.click("#files-mode");
  await page.getByText("Empty folder").waitFor();
  const reads = calls.filter(({ request }) => request.action.startsWith("changes."));
  assert(reads.every(({ request_id, request }) => request_id === null &&
    request.workspace_id === fixture.workspace && request.pane_id === fixture.pane));
  assert.deepEqual(reads.slice(1).map(({request: r}) => [r.path, r.section, r.revision]),
    [["new name", "unstaged", "r1"], ["data.bin", "untracked", "r1"]]);
  assert.deepEqual(errors, []);
});

test("Changes discards a pending diff after switching worktrees", async (t) => {
  let release;
  const { page, errors } = await start(t, structuredClone(userWorkspace), async (_, state) => {
    state.files = () => folder("", []);
    state.changes = ({ action, pane_id }) => {
      if (action === "changes.diff" && pane_id === fixture.pane) return new Promise((resolve) => {
        release = () => resolve({ text: "obsolete", size: 8, truncated: false });
      });
      if (action === "changes.diff") return { text: "current", size: 7, truncated: false };
      const branch = pane_id === fixture.pane ? "main" : "fix";
      return { relative: branch, branch, revision: branch, entries: [
        { path: "same.txt", old_path: null, index: "?", worktree: "?" },
      ] };
    };
  });
  await page.click("#toggle-files");
  await page.click("#changes-mode");
  await page.getByText("same.txt", { exact: true }).click();
  await poll(() => release);
  await page.click('#terminals [data-id="' + secondPane + '"]');
  await page.locator("#files-path").filter({ hasText: "fix" }).waitFor();
  await page.getByText("same.txt", { exact: true }).click();
  await page.locator("#file-content").waitFor();
  const reply = page.waitForResponse((response) => response.url().endsWith("/changes.diff"));
  release();
  await (await reply).finished();
  await page.evaluate(() => window.refreshWorkspace());
  assert.equal(await page.textContent("#file-content"), "current");
  assert.deepEqual(errors, []);
});

test("Commit all requires explicit review and never replays an uncertain result", async (t) => {
  const { page, calls, errors } = await start(t, structuredClone(userWorkspace), async (_, state) => {
    state.files = () => folder("", []);
    state.commitAll = () => null;
    state.changes = () => ({ relative: "lib", branch: "review", head: "abcd1234", revision: "r1", entries: [
      { path: "new <file>", old_path: null, index: "?", worktree: "?" },
      { path: "deleted", old_path: null, index: " ", worktree: "D" },
    ] });
  });
  const commits = () => calls.filter(({ request }) => request.action === "changes.commit_all");
  await page.click("#toggle-files");
  await page.click("#changes-mode");
  await page.click("#commit-review");
  const dialog = page.getByRole("dialog", { name: "Commit all changes" });
  await dialog.getByText("new <file>", { exact: true }).waitFor();
  await dialog.getByText("deleted", { exact: true }).waitFor();
  assert.match(await dialog.textContent("#commit-target"), /lib.*review/);
  const message = dialog.getByLabel("Commit message");
  await message.fill("  ");
  const confirm = dialog.getByRole("button", { name: "Commit all", exact: true });
  assert(await confirm.isDisabled());
  await message.fill("first try");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  assert.equal(commits().length, 0);
  await page.click("#commit-review");
  assert.equal(await message.inputValue(), "");
  await page.evaluate(() => {
    const fetch = window.fetch;
    window.commitAttempts = 0;
    window.fetch = (...args) => {
      if (String(args[0]).endsWith("/changes.commit_all")) window.commitAttempts++;
      return fetch(...args);
    };
  });
  await message.fill("explicit approval");
  await confirm.click();
  await page.getByText(/Commit outcome unknown/).waitFor();
  // Chromium may resend a POST on a broken pooled socket. The app must
  // issue one fetch, with one stable identity for server deduplication.
  assert.equal(await page.evaluate(() => window.commitAttempts), 1);
  assert.equal(new Set(commits().map((c) => c.request_id)).size, 1);
  assert(commits()[0].request_id);
  assert.deepEqual(commits()[0].request, { action: "changes.commit_all",
    workspace_id: fixture.workspace, pane_id: fixture.pane, revision: "r1", message: "explicit approval", confirmed: true });
  assert(await page.locator("#commit-review").isHidden());
  assert.deepEqual(errors, []);
});

test("Commit review is bound to the focused pane and clears after success", async (t) => {
  const { page, state, calls, errors } = await start(t, structuredClone(userWorkspace), async (_, state) => {
    state.files = () => folder("", []);
    state.commitAll = () => "a".repeat(40);
    state.changes = () => ({ relative: "", branch: "review", revision: "r1", entries: [
      { path: "README.md", index: "M", worktree: "M" },
    ] });
  });
  await page.click("#toggle-files");
  await page.click("#changes-mode");
  await page.click("#commit-review");
  await page.fill("#commit-message", "old selection");
  state.workspace.panes[0].cwd = "/another";
  await page.evaluate(() => window.refreshWorkspace());
  await page.locator("#commit-all").waitFor({ state: "hidden" });
  await page.click("#commit-review");
  assert.equal(await page.inputValue("#commit-message"), "");
  const oversized = "x".repeat(4097);
  await page.focus("#commit-message");
  await page.keyboard.insertText(oversized);
  assert.equal(await page.inputValue("#commit-message"), oversized);
  assert(await page.isDisabled("#commit-confirm"));
  assert.match(await page.textContent("#commit-feedback"), /4096 bytes/);
  await page.fill("#commit-message", "reviewed");
  await page.click("#commit-confirm");
  await page.getByText(/Committed aaaaaaaaaaaa/).waitFor();
  assert.equal(calls.filter(({ request }) => request.action === "changes.commit_all").length, 1);
  assert(await page.locator("#commit-review").isHidden());
  assert.deepEqual(errors, []);
});
