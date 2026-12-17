const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { captureScreenshot, screenshotPath } = require("../docs-screenshot.cjs");
const { afterBrowserReply, fixture, poll, rpc, secondPane, start, userWorkspace } = require("./fixture.cjs");
const { assertDialogActionsVisible } = require("./interactions.cjs");
const { useTeamFixture } = require("./board-fixture.cjs");
const teamCopy = require("../fixtures/agent-team-copy.json");

test("a stale setup can adopt the current baseline and retry only failed assignments", async (t) => {
  const { page, calls, errors } = await start(t, null, async (page) => {
    let startupRequest = false;
    page.on("request", (request) => { startupRequest ||= new URL(request.url()).pathname.startsWith("/api/"); });
    await page.route("**/workbench-setup.js", async (route) => {
      const response = await route.fetch();
      assert.equal(startupRequest, false);
      await route.fulfill({ response });
    });
  });
  await page.setViewportSize({ width: 1200, height: 820 });
  await page.getByTestId("open-commands").click();
  await page.getByTestId("command-palette").getByRole("button", { name: "New workspace", exact: true }).click();
  await page.getByRole("dialog", { name: "New workspace" }).getByRole("button", { name: "Fixture project" }).click();
  await page.getByRole("button", { name: "Review setup" }).click();
  const review = page.getByRole("dialog", { name: "Review setup" });
  await review.waitFor();
  const bounds = await review.boundingBox();
  assert.equal(bounds.width, 700);
  assert(bounds.height <= 500);
  assert.equal((await review.getByRole("button", { name: "Open and start 1 terminal", exact: true }).boundingBox()).height, 29);
  await review.getByText("Command details", { exact: true }).click();
  assert(await review.locator("#review-draft").evaluate((node) => node.scrollHeight > node.clientHeight));
  const command = await review.getByLabel("Development server executable", { exact: true }).boundingBox();
  const launch = await review.getByLabel("Start development server", { exact: true }).boundingBox();
  assert(launch.y + launch.height < command.y);
  assert.equal(await review.getByLabel("Development server argument 1", { exact: true }).inputValue(), "--address");
  assert.equal(await review.getByLabel("Development server argument 2", { exact: true }).inputValue(), "one two");
  await review.getByLabel("Start tests").check();
  const executable = review.getByLabel("Development server executable", { exact: true });
  const originalExecutable = await executable.inputValue();
  let release;
  let saving = false;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/setup.save_and_launch", async (route) => {
    saving = true;
    await held;
    await route.fallback();
  }, { times: 1 });
  await review.getByRole("button", { name: "Open and start 2 terminals", exact: true }).press("Enter");
  await poll(() => saving);
  const draft = review.locator("#review-draft");
  assert(await draft.evaluate((node) => node.inert));
  assert(await review.locator("#review-status").evaluate((node) => {
    const status = node.getBoundingClientRect();
    const feedback = node.parentElement.getBoundingClientRect();
    return node === document.activeElement && node.textContent === "Saving terminal setup…" &&
      status.height > 0 && status.bottom <= feedback.bottom;
  }));
  await page.keyboard.type("new command");
  assert.equal(await executable.inputValue(), originalExecutable);
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await review.screenshot({ path: join(capture, "browser-setup-save-pending.png") });
  }
  release();
  await review.getByText(/changed since you reviewed/).waitFor();
  assert.equal(await draft.evaluate((node) => node.inert), false);
  const loadBaseline = review.getByRole("button", { name: "Load current setup" });
  assert(await loadBaseline.evaluate((node) => node === document.activeElement));
  await loadBaseline.click();
  await review.getByLabel("Start tests").check();
  await review.getByRole("button", { name: "Open and start 2 terminals", exact: true }).click();
  await review.getByText(/spawn failed/i).waitFor();
  await review.getByRole("button", { name: "Retry failed launches" }).click();
  await review.waitFor({ state: "hidden" });
  const [first, second, retry] = calls.filter(({ request }) => request.action.startsWith("setup.") && request.action !== "setup.inspect");
  assert.equal(first.request.expected.assignments, null);
  assert.deepEqual(second.request.expected.assignments, first.request.assignments);
  const failed = second.request.assignments.find(({ role }) => role === "runner");
  assert.deepEqual(retry.request.launch, [failed.id]);
  assert.equal(retry.request.action, "setup.launch_reviewed");
  assert.equal(calls.filter(({ request }) => request.action === "workspace.create_manual").length, 1);
  assert.deepEqual(errors, []);
});

test("short setup recovery keeps the draft editable and both recovery actions reachable", async (t) => {
  for (const partial of [false, true]) {
    const name = "Release verification and integration";
    const root = "/fixture/projects/engineering/platform/release-verification/customer-integrations/payment-and-identity/packages/workbench-checks";
    const setup = [
      { id: "saved-agent", name: "Review", role: "agent", argv: ["cat"] },
      { id: "saved-runner", name: "Unit tests", role: "runner", argv: ["cargo", "test"] },
    ];
    const { page, calls } = await start(t, { ...userWorkspace, name, root_dir: root, setup }, async (page, state) => {
      state.launches = partial ? 1 : 0;
      await page.route("**/api/v2/actions/workspace.recent", (route) => route.fulfill({ json: {
        cursor: fixture.cursor, result: rpc("RecentProjects", [{ name, root_dir: root, last_used: 1800000000, has_setup: true }]),
      } }));
    }, { hasTouch: true });
    await page.setViewportSize({ width: 320, height: 360 });
    await page.getByRole("button", { name: "New workspace", exact: true }).tap();
    const create = page.getByRole("dialog", { name: "New workspace", exact: true });
    await create.getByRole("button", { name: name + " · Open saved setup", exact: true }).tap();
    const review = page.getByRole("dialog", { name: "Review setup", exact: true });
    await review.getByText("Command details", { exact: true }).tap();
    const executable = review.getByRole("textbox", { name: "Coding agent executable", exact: true });
    await executable.fill("edited-command");
    if (partial) await review.getByRole("checkbox", { name: "Start tests", exact: true }).tap();
    await review.getByRole("button", { name: partial ? "Save and start 2 terminals" : "Save and start 1 terminal", exact: true }).tap();
    const recovery = review.getByRole("button", { name: partial ? "Retry failed launches" : "Load current setup", exact: true });
    await review.getByText(partial ? /Setup saved. Retry failed launches/ : /Setup changed since you reviewed/).waitFor();
    await recovery.waitFor();
    await executable.scrollIntoViewIfNeeded();
    assert(await executable.evaluate((node) => {
      const field = node.getBoundingClientRect();
      const dialog = node.closest("dialog").getBoundingClientRect();
      const draft = node.closest("#review-draft").getBoundingClientRect();
      return field.height >= 44 && field.top >= Math.max(dialog.top, draft.top) - 1 &&
        field.bottom <= Math.min(dialog.bottom, draft.bottom) + 1;
    }), "the full input should be readable after scrolling back to the draft");
    await executable.tap();
    await executable.fill("keep-editing");
    assert.equal(await executable.inputValue(), "keep-editing");
    await recovery.tap();
    if (partial) {
      await review.waitFor({ state: "hidden" });
      assert(calls.some(({ request }) => request.action === "setup.launch_reviewed"));
    } else {
      assert.equal(await executable.inputValue(), "edited-command");
    }
  }
});

for (const viewport of [{ width: 320, height: 262 }, { width: 340, height: 380 }, { width: 816, height: 493 }]) {
  test(`worktree inputs and actions fit a ${viewport.width}x${viewport.height} viewport`, async (t) => {
    const repository = `/fixture/${"very-long-repository-name/".repeat(10)}project`;
    const workspace = { ...userWorkspace, project: { ...userWorkspace.project, repository } };
    const hasTouch = viewport.width === 340;
    const { page } = await start(t, workspace, undefined, { hasTouch, ignoreDefaultArgs: ["--hide-scrollbars"] });
    await page.setViewportSize(viewport);
    await page.route("**/api/v2/actions/worktree.list", (route) => route.fulfill({ json: {
      cursor: fixture.cursor,
      result: rpc("Worktrees", Array.from({ length: 7 }, (_, index) => ({
        path: `${repository}/${index}`, branch: `feature-${index}`, head: "abc",
        is_primary: index === 0, is_detached: false,
      }))),
    } }));
    await page.getByRole("button", { name: "New Git worktree" }).click();
    const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
    await dialog.getByRole("button", { name: /^Open checkout · feature-0/ }).waitFor();
    const screenshot = screenshotPath(`browser-worktree-fit-${viewport.width}.png`);
    if (screenshot) await captureScreenshot(page, page, { path: screenshot });
    const geometry = await dialog.evaluate((node) => {
      const frame = node.getBoundingClientRect();
      const visible = (selector) => {
        const control = node.querySelector(selector);
        const bounds = control.getBoundingClientRect();
        const top = document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
        return bounds.left >= frame.left && bounds.right <= frame.right &&
          bounds.top >= frame.top && bounds.bottom <= frame.bottom && control.contains(top);
      };
      return {
        horizontalOverflow: node.scrollWidth - node.clientWidth,
        dialogOverflow: node.scrollHeight - node.clientHeight,
        branch: visible("#branch"), intent: visible("[value=existing]"),
        cancel: visible("[data-close]"), create: visible("[type=submit]"),
      };
    });
    assert.deepEqual(geometry, {
      horizontalOverflow: 0, dialogOverflow: 0, branch: true, intent: true, cancel: true, create: true,
    });
    const footer = dialog.locator(".dialog-actions");
    if (hasTouch) {
      assert(await footer.getByRole("button").evaluateAll((buttons) =>
        buttons.every((button) => button.getBoundingClientRect().height >= 44)));
    }
    const actions = await footer.boundingBox();
    const last = dialog.getByRole("button", { name: /^Open checkout · feature-6/ });
    await last.focus();
    assert(await last.evaluate((control) => {
      const { x, y, width, height } = control.getBoundingClientRect();
      return control.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    }), "keyboard focus reveals the last checkout");
    assert.deepEqual(await footer.boundingBox(), actions);
  });
}

test("short worktree dialog shows pending and failed creation beside the actions", async (t) => {
  const { page } = await start(t, userWorkspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/worktree.create", async (route) => {
    await held;
    await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Branch already exists." } } });
  }, { times: 1 });
  await page.getByRole("button", { name: "New Git worktree" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
  const input = dialog.getByLabel("Branch", { exact: true });
  await input.fill("feature");
  const create = dialog.getByRole("button", { name: "Create worktree" });
  await create.focus();
  await create.press("Enter");
  const status = dialog.locator("#worktree-status");
  const visible = () => status.evaluate((node) => {
    const { x, y, width, height } = node.getBoundingClientRect();
    return node.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  });
  await status.getByText(/Creating/).waitFor();
  assert(await visible(), "the pending message is visible without scrolling");
  release();
  await status.getByText("Branch already exists.").waitFor();
  assert(await visible(), "the error is visible without scrolling");
  assert(await create.evaluate((button) => button === document.activeElement));
  assert.equal(await input.inputValue(), "feature");
});

test("worktree_intent_and_close_impact opens the exact existing checkout", async (t) => {
  const { page, calls } = await start(t, { ...userWorkspace, git_branch: "active-topic" });
  await page.route("**/api/v2/actions/worktree.list", async (route) => route.fulfill({ json: {
    result: rpc("Worktrees", [
      { path: "/fixture/a/topic", branch: "topic", head: "abcd", is_primary: false },
      { path: "/fixture/b/topic", branch: "topic", head: "efgh", is_primary: false },
    ]), cursor: fixture.cursor,
  } }));
  await page.setViewportSize({ width: 320, height: 420 });
  await page.getByRole("button", { name: "New Git worktree" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
  await dialog.getByText(/Current branch active-topic/).waitFor();
  const open = dialog.getByRole("region", { name: "Open existing checkout" });
  await open.getByRole("button", { name: "Open checkout · topic · /fixture/b/topic", exact: true }).click();
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "workspace.create_manual")
    .map(({ request }) => request.root_dir), ["/fixture/b/topic"]);
  assert(!calls.some(({ request }) => request.action === "worktree.create"));
});

test("existing checkouts scroll inside the dialog and discovery can be retried", async (t) => {
  const { page, calls } = await start(t, userWorkspace, (page) => page.emulateMedia({ colorScheme: "dark" }),
    { ignoreDefaultArgs: ["--hide-scrollbars"] });
  await page.setViewportSize({ width: 816, height: 493 });
  const checkouts = Array.from({ length: 7 }, (_, index) => ({
    path: index === 0 ? userWorkspace.root_dir : `/fixture/feature-${index}`,
    branch: index === 0 ? "main" : `feature-${index}`,
    head: "abc", is_primary: index === 0, is_detached: false,
  }));
  let attempts = 0;
  await page.route("**/api/v2/actions/worktree.list", async (route) => {
    if (++attempts <= 2) {
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Discovery failed." } } });
    } else {
      await route.fulfill({ json: { result: rpc("Worktrees", checkouts), cursor: fixture.cursor } });
    }
  });
  await page.getByRole("button", { name: "New Git worktree" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree" });
  await dialog.getByText("Discovery failed.", { exact: true }).waitFor();
  const retry = dialog.getByRole("button", { name: "Retry loading checkouts", exact: true });
  await retry.press("Enter");
  await poll(() => attempts === 2);
  await retry.waitFor();
  assert(await retry.evaluate((node) => node === document.activeElement));
  await retry.press("Enter");
  const list = dialog.locator("#worktree-list");
  const first = list.getByRole("button", { name: /main · Primary checkout/ });
  await first.waitFor();
  assert(await first.evaluate((node) => node === document.activeElement));
  assert.equal(await list.getByRole("button").count(), 7);
  const footer = dialog.locator(".dialog-actions");
  const before = await footer.boundingBox();
  assert(await list.evaluate((node) => node.scrollHeight > node.clientHeight));
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-checkouts.png") });
  const last = list.getByRole("button", { name: /^Open checkout · feature-6/ });
  await last.focus();
  assert(await list.evaluate((node) => node.scrollTop > 0));
  assert.deepEqual(await footer.boundingBox(), before);
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-checkouts-end.png") });
  await page.route("**/api/v2/actions/workspace.create_manual", (route) => route.fulfill({ status: 500, json: {
    error: { code: "io_error", message: "Could not open checkout." },
  } }), { times: 1 });
  await last.press("Enter");
  await dialog.getByText("Could not open checkout.", { exact: true }).waitFor();
  assert(await last.evaluate((node) => node === document.activeElement));
  if (capture) await page.screenshot({ path: join(capture, "browser-worktree-open-failed.png") });
  await last.press("Enter");
  await dialog.waitFor({ state: "hidden" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "workspace.create_manual")
    .map(({ request }) => request.root_dir), ["/fixture/feature-6"]);
});

test("worktree retry uses explicit branch intent and dirty removal requires confirmation", async (t) => {
  const { page, calls } = await start(t);
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Worktrees" }).click();
  const dialog = page.getByRole("dialog", { name: "New Git Worktree", exact: true });
  assert.equal((await dialog.boundingBox()).width, 420);
  const checkout = dialog.getByRole("button", { name: /main · Primary checkout/ });
  await checkout.waitFor();
  const branch = dialog.getByLabel("Branch", { exact: true });
  assert((await branch.boundingBox()).y < (await checkout.boundingBox()).y);
  assert(await branch.evaluate((node) => node === document.activeElement));
  await dialog.getByLabel("Branch", { exact: true }).fill("feature");
  const create = dialog.getByRole("button", { name: "Create worktree" });
  await create.press("Enter");
  await dialog.getByText("Branch already exists.").waitFor();
  assert(await create.evaluate((node) => node === document.activeElement));
  await dialog.getByRole("radio", { name: "Use an existing branch" }).check();
  await dialog.getByRole("button", { name: "Create worktree" }).click();
  await page.getByRole("heading", { name: "feature" }).waitFor();
  await page.getByText("Worktree opened · /fixture/project", { exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.action === "worktree.create")
    .map(({ request }) => [request.repo_dir, request.branch, request.intent]),
  [[userWorkspace.root_dir, "feature", "create"], [userWorkspace.root_dir, "feature", "existing"]]);

  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const close = page.getByRole("dialog", { name: "Close workspace?" });
  for (const action of ["Cancel", "Close workspace"]) {
    assert.equal((await close.getByRole("button", { name: action, exact: true }).boundingBox()).height, 29);
  }
  const teardown = close.getByLabel("Stop Compose services");
  assert.equal(await close.locator("#close-workspace-branch").textContent(), "feature");
  const warning = close.getByText("Worktree has uncommitted changes", { exact: true });
  assert(await warning.isVisible());
  assert((await warning.boundingBox()).y < (await teardown.boundingBox()).y);
  await teardown.check();
  await close.getByLabel("Remove Git worktree").check();
  const confirm = close.getByLabel("Confirm removal of a worktree with local changes");
  assert.equal(await confirm.isChecked(), false);
  await close.getByRole("button", { name: "Close workspace" }).click();
  await close.getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
  await confirm.check();
  await close.getByRole("button", { name: "Close workspace" }).click();
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const data = calls.find(({ request }) => request.action === "workspace.close").request;
  assert.equal(data.workspace_id, fixture.workspace);
  assert(data.compose_down && data.remove_worktree && data.force_remove_worktree);
  // Without team worktrees there is nothing of the team's to remove.
  assert.equal(data.remove_clean_team_worktrees, false);
  assert.equal(await close.getByText(/clean worktree/).count(), 0);
});

const teamWorktree = (agent, values = {}) => ({
  path: "/fixture/project/.daedalus/worktrees/" + agent, branch: "team/" + agent, base_branch: "main", agent,
  created_at_ms: 123, agent_on_board: false, uncommitted: 0, changes: [], ahead: 0, merged: true, ...values,
});

test("close waits for team status, permits cancel and warns when the board is unavailable", async (t) => {
  const { page, calls } = await start(t);
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  await page.route("**/api/v2/actions/agent.board", async (route) => {
    await held;
    await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Unavailable" } } });
  });
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  const submit = dialog.getByRole("button", { name: "Close workspace" });
  for (const cancel of [true, false]) {
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Close workspace" }).click();
    await dialog.getByText("Checking team status…").waitFor();
    assert(await submit.isDisabled());
    await dialog.locator("form").evaluate((form) => form.requestSubmit());
    if (cancel) await dialog.getByRole("button", { name: "Cancel" }).click();
  }
  release();
  await dialog.getByText("Team status unavailable. Closing stops any running team.").waitFor();
  assert(await submit.isEnabled());
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
});

test("Closing a workspace with a team offers to remove its clean worktrees", async (t) => {
  const { page, calls, state } = await start(t);
  useTeamFixture(state);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.team = { id: "77777777-0000-4000-8000-000000000003", name: "Team", members: ["lead"], extra_agents: 2,
    extra_used: 0, started_at_ms: 1 };
  state.teamWorktrees = [teamWorktree("builder-1"), teamWorktree("builder-2"),
    teamWorktree("builder-3", { uncommitted: 3, changes: ["a", "b", "c"] })];
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const close = page.getByRole("dialog", { name: "Close workspace?" });
  const labels = teamCopy.worktree_labels;
  await close.getByText(labels.close_stops_team, { exact: true }).waitFor();
  const remove = close.getByRole("checkbox", { name: "Remove 2 clean worktrees", exact: true });
  await remove.waitFor();
  assert(await remove.isChecked(), "on by default");
  await close.getByText("Ignored files in them are deleted too.", { exact: true }).waitFor();
  await close.getByText("builder-3's worktree has 3 uncommitted changes and is kept.", { exact: true }).waitFor();
  // The team note comes first, then the checkbox, what goes with it, and what is kept.
  const order = await close.locator("#close-team").evaluate((node) =>
    [...node.querySelectorAll("p, label, li")].filter((child) => !child.hidden && child.textContent.trim())
      .map((child) => child.textContent.trim()));
  assert.deepEqual(order, [labels.close_stops_team, "Remove 2 clean worktrees", "Ignored files in them are deleted too.",
    "builder-3's worktree has 3 uncommitted changes and is kept."]);
  assert.deepEqual(calls.filter(({ request }) => request.action === "team.worktrees").map(({ request }) => request),
    [{ action: "team.worktrees", workspace_id: fixture.workspace }]);
  await close.getByRole("button", { name: "Close workspace", exact: true }).click();
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const data = calls.find(({ request }) => request.action === "workspace.close").request;
  assert.equal(data.remove_clean_team_worktrees, true);
  assert.deepEqual(data.reviewed_team_worktrees, state.teamWorktrees.slice(0, 2)
    .map(({ path, branch, base_branch, agent, created_at_ms }) => ({ path, branch, base_branch, agent, created_at_ms })));
});

test("Closing a workspace keeps one clean team worktree when its box is cleared", async (t) => {
  const { page, calls, state } = await start(t);
  useTeamFixture(state);
  state.teamWorktrees = [teamWorktree("builder-1")];
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const close = page.getByRole("dialog", { name: "Close workspace?" });
  const remove = close.getByRole("checkbox", { name: "Remove 1 clean worktree", exact: true });
  await remove.waitFor();
  await close.getByText("Ignored files in it are deleted too.", { exact: true }).waitFor();
  // No team runs, so nothing stops first.
  assert.equal(await close.getByText(teamCopy.worktree_labels.close_stops_team, { exact: true }).count(), 0);
  await remove.uncheck();
  await close.getByText("Ignored files in it are deleted too.", { exact: true }).waitFor();
  await close.getByRole("button", { name: "Close workspace", exact: true }).click();
  await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
  const data = calls.find(({ request }) => request.action === "workspace.close").request;
  assert.equal(data.remove_clean_team_worktrees, false);
});

test("Close workspace shortcuts only toggle available cleanup options before confirmation", async (t) => {
  const workspace = { ...userWorkspace, git_branch: "feature",
    git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 }, compose_teardown_available: true };
  let release;
  let submitted;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.close", async (route) => {
      submitted = route.request().postDataJSON().request;
      await held;
      await route.fulfill({ status: 400, json: { error: { code: "invalid_request", message: "Workspace close failed." } } });
    });
  });
  await page.getByRole("button", { name: "Workspace actions" }).click();
  await page.getByRole("button", { name: "Close workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  const compose = dialog.getByLabel("Stop Compose services");
  const remove = dialog.getByLabel("Remove Git worktree");
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await page.keyboard.press("f");
  assert(!await force.isChecked());
  await page.keyboard.press("Control+c");
  assert(!await compose.isChecked());
  await page.keyboard.press("c");
  assert(await compose.isChecked());
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert(await remove.isChecked() && await force.isChecked());
  await page.keyboard.press("w");
  assert(!await remove.isChecked() && !await force.isChecked());
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert.equal(submitted, undefined);
  await dialog.getByRole("button", { name: "Close workspace", exact: true }).press("Enter");
  await poll(() => Boolean(submitted));
  assert(submitted.compose_down && submitted.remove_worktree && submitted.force_remove_worktree);
  await page.keyboard.press("c");
  await page.keyboard.press("w");
  await page.keyboard.press("f");
  assert(await compose.isChecked() && await remove.isChecked() && await force.isChecked());
  release();
  await dialog.getByText("Workspace close failed.", { exact: true }).waitFor();
});

test("short Close workspace keeps its actions visible while dirty cleanup controls scroll", async (t) => {
  const workspace = { ...userWorkspace, git_branch: "feature",
    git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 }, compose_teardown_available: true };
  const { page, calls } = await start(t, workspace, undefined, { hasTouch: true });
  await page.setViewportSize({ width: 320, height: 262 });
  await page.getByRole("heading", { name: userWorkspace.name, exact: true }).waitFor();
  await page.getByRole("button", { name: "Launch and workspace actions", exact: true }).tap();
  await page.getByRole("button", { name: "Close workspace", exact: true }).tap();
  const dialog = page.getByRole("dialog", { name: "Close workspace?", exact: true });
  const close = dialog.getByRole("button", { name: "Close workspace", exact: true });
  const remove = dialog.getByRole("checkbox", { name: "Remove Git worktree", exact: true });
  const force = dialog.getByRole("checkbox", { name: "Confirm removal of a worktree with local changes", exact: true });
  await assertDialogActionsVisible(dialog, 2);
  const position = await close.boundingBox();
  await remove.locator("..").tap();
  await force.waitFor();
  const impact = dialog.getByTestId("workspace-close-impact");
  assert.match(await impact.textContent(), /Removal needs confirmation/);
  assert(await impact.evaluate((node) => {
    const bounds = node.getBoundingClientRect();
    return bounds.top >= 0 && bounds.bottom <= innerHeight;
  }));
  await assertDialogActionsVisible(dialog, 2);
  assert.deepEqual(await close.boundingBox(), position);
  const screenshot = screenshotPath("browser-close-workspace-short.png");
  if (screenshot) await captureScreenshot(page, dialog, { path: screenshot });
  await close.tap();
  await dialog.getByRole("status").getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
  await assertDialogActionsVisible(dialog, 2);
  await force.locator("..").tap();
  assert(await force.isChecked());
  await assertDialogActionsVisible(dialog, 2);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).tap();
  await dialog.waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
});

test("worktree_intent_and_close_impact updates for fresh dirty state and keeps coarse controls reachable", async (t) => {
  const gitStatus = { is_worktree: true, dirty: false, ahead: 0, behind: 0 };
  const workspace = { ...userWorkspace, git_status: gitStatus, git_branch: "feature",
    compose_teardown_available: true };
  let release;
  let requests = 0;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  const { page, state } = await start(t, workspace, async (page) => {
    await page.route("**/api/v2/actions/workspace.close", async (route) => {
      requests++;
      await held;
      await route.fulfill({ status: 500, json: { error: { code: "io_error", message: "Workspace close failed." } } });
    });
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await page.setViewportSize({ width: 1024, height: 720 });
  await page.getByRole("button", { name: "Workspace actions" }).press("Enter");
  await page.getByRole("button", { name: "Close workspace", exact: true }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  const cancel = dialog.getByRole("button", { name: "Cancel" });
  const close = dialog.getByRole("button", { name: "Close workspace", exact: true });
  const remove = dialog.getByLabel("Remove Git worktree");
  const compose = dialog.getByLabel("Stop Compose services");
  for (const control of [cancel, close, remove.locator(".."), compose.locator("..")]) {
    assert((await control.boundingBox()).height >= 44);
  }
  await page.setViewportSize({ width: 320, height: 640 });
  assert(await close.evaluate((node) => {
    const face = getComputedStyle(node, "::after");
    const button = node.getBoundingClientRect();
    const text = document.createRange();
    text.selectNodeContents(node);
    const lines = [...text.getClientRects()].filter((line) => line.width > 0);
    return button.height >= 44 && lines.length > 0 && lines.every((line) =>
      line.top >= button.top + parseFloat(face.top) &&
      line.bottom <= button.bottom - parseFloat(face.bottom));
  }), "the phone-width Close action fits within its button face");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) await page.screenshot({ path: join(capture, "browser-close-workspace-touch.png") });
  await remove.check();
  await compose.check();
  const impact = dialog.getByTestId("workspace-close-impact");
  assert.equal(await impact.textContent(), "Stop Compose · Remove checkout");
  await compose.focus();
  state.workspace = { ...workspace, compose_teardown_available: false, git_status: { ...gitStatus, dirty: true } };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.getByText("Worktree has uncommitted changes", { exact: true }).waitFor();
  assert.equal(await impact.textContent(), "Compose unchanged · Removal needs confirmation");
  await page.waitForFunction((node) => node === document.activeElement, await cancel.elementHandle());
  assert.equal(await compose.isChecked(), false);
  assert.equal(await remove.isChecked(), true);
  assert.equal(await dialog.getByLabel("Confirm removal of a worktree with local changes").isChecked(), false);
  await close.press("Enter");
  await dialog.getByText("Confirm removal of the worktree with local changes before closing.").waitFor();
  assert.equal(requests, 0);
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await force.check();
  assert.equal(await impact.textContent(), "Compose unchanged · Remove dirty checkout");
  for (const [control, tone] of [[remove, "--warning"], [force, "--danger"]]) {
    assert(await control.evaluate((node, property) => {
      const style = getComputedStyle(node);
      const theme = getComputedStyle(document.documentElement);
      return style.appearance === "none" && node.offsetWidth === 16 && node.offsetHeight === 16 &&
        style.getPropertyValue("--checkbox-ink").trim() === theme.getPropertyValue(property).trim() &&
        getComputedStyle(node, "::before").maskImage.includes("/workbench-icons/check.svg");
    }, tone));
  }
  const request = page.waitForRequest((request) => request.url().endsWith("/workspace.close"));
  await close.press("Enter");
  const submit = (await request).postDataJSON().request;
  assert(submit.remove_worktree && submit.force_remove_worktree);
  assert(await force.isDisabled() && await remove.isDisabled());
  release();
  await dialog.getByText("Workspace close failed.", { exact: true }).waitFor();
  await page.waitForFunction((node) => node === document.activeElement, await close.elementHandle());
  assert.equal(await remove.isDisabled(), false);
});

test("close review follows changes to a background worktree", async (t) => {
  const other = { ...userWorkspace, id: "88888888-2222-4333-8444-555555555555", name: "Background",
    git_branch: "feature", git_status: { is_worktree: true, dirty: true, ahead: 0, behind: 0 } };
  const { page, state, calls } = await start(t, userWorkspace, (_, state) => {
    state.workspaces = [userWorkspace, other];
  });
  const opener = page.getByRole("button", { name: "Close Background", exact: true });
  const dialog = page.getByRole("dialog", { name: "Close workspace?" });
  await opener.press("Enter");
  await dialog.getByLabel("Remove Git worktree").check();
  const force = dialog.getByLabel("Confirm removal of a worktree with local changes");
  await force.check();
  state.workspaces[1] = { ...other, git_branch: "changed-branch" };
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.getByText("changed-branch", { exact: true }).waitFor();
  assert.equal(await force.isChecked(), false);
  state.workspaces.pop();
  await page.evaluate(() => refreshWorkspace(true));
  await dialog.waitFor({ state: "hidden" });
  assert(!calls.some(({ request }) => request.action === "workspace.close"));
});

for (const initiallyAvailable of [false, true]) {
  test(`an unavailable Compose teardown leaves ordinary close available (${initiallyAvailable ? "after refresh" : "at open"})`, async (t) => {
    const workspace = { ...userWorkspace, compose_project_name: "external-demo", compose_teardown_available: initiallyAvailable };
    const { page, calls, state } = await start(t, workspace);
    await page.getByRole("button", { name: "Workspace actions" }).click();
    await page.getByRole("button", { name: "Close workspace" }).click();
    const close = page.getByRole("dialog", { name: "Close workspace?" });
    const teardown = close.getByLabel("Stop Compose services");
    if (initiallyAvailable) {
      await teardown.check();
      state.workspace = { ...workspace, compose_teardown_available: false };
      await page.evaluate(() => refreshWorkspace(true));
    }
    assert.equal(await teardown.isVisible(), false);
    assert.equal(await teardown.isChecked(), false);
    await close.getByText("Compose teardown unavailable", { exact: true }).waitFor();
    await close.getByRole("button", { name: "Close workspace" }).click();
    await page.getByRole("heading", { name: "No workspaces open", exact: true }).waitFor();
    assert.equal(calls.find(({ request }) => request.action === "workspace.close").request.compose_down, false);
  });
}

for (const outcome of ["trace", "empty", "error"]) {
  test(`an older Runner failure ${outcome} cannot update a reopened inspection`, async (t) => {
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    let pending = false;
    const { page } = await start(t);
    await page.getByTestId("terminal-" + secondPane).click();
    await page.route("**/api/v2/actions/terminal.failure_trace", async (route) => {
      pending = true;
      await held;
      const headers = { "x-fixture-held": "true" };
      if (outcome === "error") {
        await route.fulfill({ headers, status: 500, json: { error: { code: "io_error", message: "Old failure inspection error." } } });
        return;
      }
      const trace = outcome === "trace" ? { output: "Retired failure trace", command: "old-command", exit_code: 9 } : null;
      await route.fulfill({ headers, json: { result: rpc("FailureTrace", trace), cursor: fixture.cursor } });
    }, { times: 1 });
    const inspect = async () => {
      await page.getByRole("button", { name: "Terminal actions" }).click();
      await page.getByRole("button", { name: "Inspect runner failure" }).click();
    };
    const dialog = page.locator("#failure-dialog");
    const choices = dialog.locator("#failure-agent option:not(:disabled)");
    await inspect();
    await poll(() => pending);
    const close = dialog.getByRole("button", { name: "Close", exact: true });
    assert.equal(await close.innerText(), "");
    assert.equal(await close.getAttribute("title"), "Close");
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
    await page.setViewportSize({ width: 320, height: 640 });
    const target = await close.boundingBox();
    assert(target.width >= 44 && target.height >= 44 && target.width < 56);
    await close.press("Enter");
    await inspect();
    await dialog.getByText("Expected marker was absent", { exact: false }).waitFor();
    const late = page.waitForResponse((response) => response.headers()["x-fixture-held"] === "true");
    release();
    await afterBrowserReply(page, await late);
    assert.match(await dialog.locator("#failure-output").textContent(), /Expected marker was absent/);
    assert.equal(await dialog.locator("#failure-check").textContent(), "run-check · Exit 4");
    assert.deepEqual(await choices.evaluateAll((nodes) => nodes.map((node) => node.value)), [fixture.pane]);
  });
}
