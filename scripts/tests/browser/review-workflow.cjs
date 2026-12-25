const assert = require("node:assert/strict");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { fixture, row, secondPane, start, userWorkspace } = require("./fixture.cjs");

test("review a changed file and peek at checks without leaving the active terminal", async (t) => {
  const branch = "feature/healthcheck";
  const root = "/projects/orbit";
  const workspace = {
    ...userWorkspace, name: "Orbit", root_dir: root, git_branch: branch,
    project: { repository: root, tools: [] },
    panes: userWorkspace.panes.map((pane) => ({ ...pane, cwd: root, role: "agent" })),
  };
  const diff = [
    "diff --git a/service.py b/service.py",
    "--- a/service.py",
    "+++ b/service.py",
    "@@ -1,2 +1,3 @@",
    " def health():",
    '-    return {"service": "orbit"}',
    '+    return {"service": "orbit",',
    '+            "status": "ok"}',
  ].join("\n");
  const { page, errors } = await start(t, workspace, async (_, state) => {
    state.copySnapshot = { seq: 9, cursor: { visible: true, col: 2, row: 3 } };
    state.copyRows = ["$ git status --short", " M service.py", " M test_service.py", "$ "]
      .map((text, index) => row(text, index, 12 + index));
    state.files = () => ({ relative: "", entries: [], next_offset: null, fallback: false });
    state.changes = ({ action }) => action === "changes.diff"
      ? { text: diff, truncated: false, size: diff.length }
      : { relative: "", branch, head: "da7a", revision: "r1",
        entries: ["service.py", "test_service.py"].map((path) => ({
          path, index: " ", worktree: "M", unstaged: { added: 2, deleted: 1 },
        })) };
    state.tasks = {
      revision: 1, tabs: [], parked: [],
      names: { [fixture.pane]: "Review", [secondPane]: "Checks" },
    };
    state.terminalTail = () => ["$ python3 -m unittest", "...", "Ran 3 tests in 0.02s", "OK"];
  });

  await page.click("#toggle-files");
  await page.click("#changes-mode");
  await page.locator("#files-list button").first().click();
  await page.locator("#file-content .diff-hunk").waitFor();
  assert.equal(await page.textContent("#file-content"), diff);
  assert.equal(await page.locator(".diff-added").count(), 2);
  assert.equal(await page.locator(".diff-removed").count(), 1);
  const changes = screenshotPath("browser-changes.png");
  if (changes) await captureScreenshot(page, page, { path: changes });
  await page.click("#toggle-files");
  await page.click("#organize-terminals");
  await page.fill("#task-search", "Checks");
  await page.click("#task-peek");
  await page.getByText(/Ran 3 tests/).waitFor();
  assert.equal(await page.inputValue("#task-panes"), secondPane);
  // A list shows its rows; only a drop-down needs the caret.
  assert.equal(await page.locator("#task-panes").evaluate((list) => getComputedStyle(list).backgroundImage), "none");
  const organize = screenshotPath("browser-organize.png");
  if (organize) await captureScreenshot(page, page, { path: organize });
  await page.keyboard.press("Escape");
  assert.equal(await page.locator('#terminals [aria-current="true"]').getAttribute("data-id"), fixture.pane);
  assert.deepEqual(errors, []);
});

test("Changes keeps long patches and untracked files plain and selectable", async (t) => {
  const raw = "@@ -1 +1 @@\n+<button>literal</button>\n";
  const long = raw + "+line\n".repeat(2000);
  const { page, errors } = await start(t, userWorkspace, async (_, state) => {
    state.files = () => ({ relative: "", entries: [], next_offset: null, fallback: false });
    state.changes = ({ action, section }) => {
      if (action === "changes.diff") {
        const text = section === "untracked" ? raw : long;
        return { text, truncated: false, size: text.length };
      }
      return { relative: "", branch: "main", revision: "r1", entries: [
        { path: "patch.txt", index: "?", worktree: "?" },
        { path: "large.txt", index: " ", worktree: "M" },
      ] };
    };
  });
  await page.click("#toggle-files");
  await page.click("#changes-mode");
  for (const [path, text] of [["patch.txt", raw], ["large.txt", long]]) {
    await page.locator("#files-list button").filter({ hasText: path }).click();
    await page.locator("#file-content").waitFor();
    assert.equal(await page.textContent("#file-content"), text);
    assert.equal(await page.locator("#file-content *").count(), 0);
  }
  assert.deepEqual(errors, []);
});
