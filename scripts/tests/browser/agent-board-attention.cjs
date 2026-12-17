const assert = require("node:assert/strict");
const { join } = require("node:path");
const { test } = require("node:test");
const { fixture, poll, replacementPane, secondPane, spawnedPane, clickRefresh, start, userWorkspace, uuid } = require("./fixture.cjs");
const { assertResponsiveBoardFields, goalLineButton, refreshAttentionFixture, reviewTask, setupAttentionFixture } = require("./board-fixture.cjs");

test("Agent Board makes approval explicit and lets the selected participant claim and finish", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.emulateMedia({ colorScheme: "dark" });
  state.board.participants = [
    { name: "lead", pane: fixture.pane, online: true },
    { name: "worker", pane: secondPane, online: true },
  ];
  state.board.orchestrator = "lead";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  assert.equal(await board.getByRole("navigation", { name: "Agent Board destinations" }).count(), 0);
  const details = board.getByRole("region", { name: "Task details", exact: true });
  for (const goal of ["First proposed", "Run the fixture"]) {
    await board.getByRole("button", { name: "Propose task", exact: true }).click();
    const dispatch = board.getByRole("region", { name: "Propose task", exact: true });
    const recipient = dispatch.getByLabel("Recipient", { exact: true });
    await page.keyboard.press("Tab");
    assert(await recipient.evaluate((node) => {
      const probe = document.createElement("span");
      probe.style.color = "var(--focus)";
      node.after(probe);
      const focusInk = getComputedStyle(probe).color;
      probe.remove();
      const style = getComputedStyle(node);
      return document.activeElement === node && node.matches(":focus-visible") &&
        style.outlineStyle === "none" && style.boxShadow === focusInk + " 0px -2px 0px 0px inset" &&
        node.getBoundingClientRect().height === 34;
    }), "the Recipient select uses the shared field height and visible keyboard focus");
    if (goal === "First proposed") {
      const touch = await page.context().newCDPSession(page);
      await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
      assert.equal((await recipient.boundingBox()).height, 44);
      await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
    }
    await recipient.selectOption("worker");
    for (const label of ["Goal", "Done when"]) {
      const field = dispatch.getByLabel(label, { exact: true });
      assert(await field.evaluate((node) =>
        node instanceof HTMLTextAreaElement && node.rows === 2 &&
        node.required && getComputedStyle(node).resize === "vertical"));
      await field.fill("First line");
      await field.press("End");
      await field.press("Enter");
      await field.press("X");
      assert.equal(await field.inputValue(), "First line\nX");
    }
    await dispatch.getByLabel("Goal").fill(goal);
    await dispatch.getByLabel("Done when").fill("Output is green");
    await dispatch.getByLabel(/Artifact references/).fill("test-report.txt");
    await dispatch.getByRole("button", { name: "Propose task", exact: true }).click();
    await dispatch.waitFor({ state: "hidden" });
  }
  for (const goal of ["Run the fixture", "First proposed"]) {
    await reviewTask(page, board, goal).click();
    await details.getByText("Output is green", { exact: true }).waitFor();
    await details.getByText("test-report.txt", { exact: true }).waitFor();
    const approve = details.getByRole("button", { name: "Approve task", exact: true });
    const approvalChrome = await approve.evaluate((node) => {
      const style = getComputedStyle(node);
      return {
        height: node.getBoundingClientRect().height,
        border: style.borderTopColor,
        fill: style.backgroundColor,
      };
    });
    assert.equal(approvalChrome.height, 29);
    for (const [label, icon] of [["Approve task", "check"], ["Reject task", "close"], ["Cancel task", "close"]]) {
      const action = details.getByRole("button", { name: label, exact: true });
      assert.equal(await action.getAttribute("data-icon"), icon);
    }
    // Approve task is the drawer's one primary decision, framed like every primary button.
    assert(await approve.evaluate((node) => node.classList.contains("primary")), JSON.stringify(approvalChrome));
    assert.notEqual(approvalChrome.border, "rgba(0, 0, 0, 0)", JSON.stringify(approvalChrome));
    // Approve task ends the footer, so Tab reaches it from Reject task.
    await details.getByRole("button", { name: "Reject task", exact: true }).focus();
    await page.keyboard.press("Tab");
    assert(await approve.evaluate((node) => node.matches(":focus-visible")
      && getComputedStyle(node).boxShadow !== "none"));
    await approve.press("Enter");
    await details.waitFor({ state: "hidden" });
  }
  await board.getByText("Task approved.", { exact: true }).waitFor();
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    const viewport = page.viewportSize();
    await page.setViewportSize({ width: 1440, height: 800 });
    await board.screenshot({ path: join(capture, "browser-agent-board-task-approved.png") });
    if (viewport) await page.setViewportSize(viewport);
  }
  assert(!calls.some(({ request }) => request.action === "agent.claim"));
  // Claim next is in the agent's drawer, which its card's Details opens.
  await board.locator('[data-agent-card][data-focus-group="worker"]')
    .getByRole("button", { name: "Details · worker", exact: true }).click();
  await board.getByRole("region", { name: "worker", exact: true })
    .getByRole("button", { name: "Claim next", exact: true }).click();
  await board.getByText("Claimed Run the fixture.", { exact: true }).waitFor();
  const reportResult = details.getByRole("button", { name: "Report result", exact: true });
  assert.equal(await reportResult.getAttribute("data-icon"), "output");
  const cancel = details.getByRole("button", { name: "Cancel task", exact: true });
  // Report result is the footer's primary decision, last in its row.
  assert((await reportResult.boundingBox()).x > (await cancel.boundingBox()).x);
  await reportResult.click();
  const finish = board.getByRole("region", { name: "Report result", exact: true });
  await finish.getByText("Output is green", { exact: true }).waitFor();
  const brief = finish.locator(".board-brief");
  assert.deepEqual(await brief.locator("dt").allTextContents(),
    ["Goal", "Done when", "Artifacts", "Sender", "Recipient"]);
  assert(await brief.evaluate((node) => {
    const terms = [...node.querySelectorAll("dt")];
    const valueColumn = terms[0].nextElementSibling.getBoundingClientRect().x;
    return terms.every((term) => {
      const caption = term.getBoundingClientRect();
      const value = term.nextElementSibling.getBoundingClientRect();
      return caption.top === value.top && caption.right < value.x && value.x === valueColumn;
    });
  }), "phone reports put each caption beside its value");
  assert.deepEqual(await brief.getByRole("listitem").allTextContents(), ["test-report.txt"]);
  const choices = finish.getByRole("group", { name: "Outcome", exact: true });
  await assertResponsiveBoardFields(page, finish, ["Result"], [brief, choices]);
  const completed = choices.getByRole("radio", { name: "Completed", exact: true });
  const blocked = choices.getByRole("radio", { name: "Blocked", exact: true });
  assert(await choices.isVisible());
  assert(await completed.isChecked());
  const result = finish.getByLabel("Result", { exact: true });
  await result.focus();
  await page.keyboard.press("Tab");
  assert(await completed.evaluate((input) => document.activeElement === input));
  await page.keyboard.press("ArrowRight");
  assert(await blocked.isChecked());
  assert(!(await completed.isChecked()));
  assert(await blocked.evaluate((input) => {
    const rect = input.parentElement.getBoundingClientRect();
    const earlier = input.parentElement.previousElementSibling.getBoundingClientRect();
    const style = getComputedStyle(input.nextElementSibling);
    return document.activeElement === input && style.outlineStyle === "none" && style.boxShadow.includes("0px -2px") &&
      rect.y === earlier.y && rect.height >= 44 && earlier.height >= 44;
  }));
  await page.keyboard.press("ArrowLeft");
  assert(await completed.isChecked());
  for (const overlong of ["x".repeat(4097), "🚀".repeat(1024) + "x"]) {
    await result.fill("");
    await page.keyboard.insertText(overlong);
    await finish.getByRole("button", { name: "Save task outcome" }).click();
    await finish.getByText("Result must be at most 4096 UTF-8 bytes.").waitFor();
    assert.equal(await result.inputValue(), overlong);
    assert(!calls.some(({ request }) => request.action === "agent.finish"));
  }
  await result.fill("All green");
  await blocked.focus();
  await page.keyboard.press("Enter");
  assert(await blocked.isChecked());
  assert(!calls.some(({ request }) => request.action === "agent.finish"));
  await page.keyboard.press("ArrowLeft");
  assert(await completed.isChecked());
  for (const [control, icon] of [
    [finish.getByRole("heading", { name: "Report result" }), "output"],
    [finish.getByRole("button", { name: "Back", exact: true }), "chevron-left"],
    [finish.getByRole("button", { name: "Save task outcome" }), "save"],
  ]) {
    assert(await control.evaluate((node, target) =>
      getComputedStyle(node, "::before").maskImage.includes(`/workbench-icons/${target}.svg`), icon));
  }
  await finish.getByRole("button", { name: "Save task outcome" }).click();
  await board.getByText("Task finished.").waitFor();
  assert(calls.some(({ request }) => request.action === "agent.finish" && request.outcome === "completed"));
  const outcome = board.getByRole("log").getByRole("article", { name: "Completed · worker · Run the fixture", exact: true })
    .getByRole("button", { name: "Details", exact: true });
  await outcome.click();
  const retained = board.getByRole("region", { name: "Result details", exact: true });
  assert(await retained.locator("#board-drawer-content").getByText("test-report.txt", { exact: true }).isVisible());
  const followupAction = retained.getByRole("button", { name: "Follow-up task", exact: true });
  await followupAction.focus();
  await page.setViewportSize({ width: 1440, height: 900 });
  state.board.recent.push({
    sequence: state.board.recent.at(-1).sequence + 1,
    kind: "message", from: "lead", to: "worker", text: "New activity",
  });
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await board.getByText(/New activity/).waitFor();
  assert(await followupAction.evaluate((node) => node === document.activeElement));
  assert(await retained.locator("#board-drawer-content").getByText("test-report.txt", { exact: true }).isVisible());
  await followupAction.click();
  const followup = board.getByRole("region", { name: "Propose task", exact: true });
  assert.equal(await followup.getByLabel("Goal").inputValue(), "Run the fixture");
  assert.equal(await followup.getByLabel("Done when").inputValue(), "Output is green");
  assert.equal(await followup.getByLabel(/Artifact references/).inputValue(), "test-report.txt");
  await followup.getByText("All green", { exact: true }).waitFor();
  assert.equal(calls.find(({ request }) => request.action === "agent.finish").request.name, "worker");
});

const decisionQueue = require("../fixtures/workbench-ux-scenarios.json").board_decision_queue;
test(decisionQueue.id + " keeps approvals above the agent filter on the work", async (t) => {
  const { page, state } = await start(t);
  const { seed, expected } = decisionQueue;
  const [lead, worker, reviewer] = seed.participants;
  const { proposal, plan } = setupAttentionFixture(state);
  proposal.goal = seed.proposal;
  proposal.from = lead;
  proposal.to = worker;
  plan.goal = seed.goal;
  state.board.tasks = [{ ...state.board.tasks[0], goal: seed.queued, to: reviewer }];
  state.board.participants = [
    { ...state.board.participants[0], name: lead },
    { ...state.board.participants[1], name: worker, online: true },
    { name: reviewer, pane: spawnedPane, online: true },
  ];
  await page.setViewportSize({ width: 390, height: 900 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const needs = board.getByRole("region", { name: expected.decisionSection, exact: true });
  await needs.getByText(proposal.goal, { exact: true }).waitFor();
  assert.equal(await board.getByText(proposal.goal, { exact: true }).count(), 1);
  // Filtering the work to one agent leaves every decision in Needs you.
  const filter = board.getByRole("button", { name: "Show tasks for " + seed.recipientFilter, exact: true });
  await filter.click();
  await board.getByText("Showing tasks for " + seed.recipientFilter, { exact: true }).waitFor();
  const queued = board.locator('[data-work-column="queued"]');
  assert.equal(await queued.locator("h4").textContent(), expected.workColumns[0] + " · 1");
  assert(await needs.getByText(proposal.goal, { exact: true }).isVisible());
  assert(await needs.getByRole("button", { name: "Review", exact: true }).isVisible());
  assert(await queued.getByRole("button", { name: seed.queued, exact: true }).isVisible());
  assert(await goalLineButton(board, state.plans.active?.goal).isVisible());
  // The goal's next step is in the goal drawer, not on a plan card above the work.
  assert.equal(await board.getByText("Next · You review revision 4", { exact: true }).count(), 0);
  const review = needs.getByRole("button", { name: "Review task", exact: true });
  await review.press("Enter");
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByRole("heading", { name: proposal.goal, exact: true }).waitFor();
  await details.getByRole("button", { name: "Close", exact: true }).press("Enter");
  assert(await review.evaluate((node) => node === document.activeElement));
  state.board.mode = "auto_start";
  await refreshAttentionFixture(page);
  await board.getByRole("button", { name: "Dispatch task", exact: true }).waitFor();
  assert.equal(await filter.getAttribute("aria-pressed"), "true");
  assert(await review.isVisible());
  assert(await needs.getByRole("button", { name: "Review", exact: true }).isVisible());
});

test("Agent Board Escape returns a revision review to the control that opened it", async (t) => {
  const { page, state } = await start(t);
  setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  const footer = drawer.locator("#board-drawer-footer");
  const attentionReview = board.getByRole("button", { name: "Review", exact: true });
  const goalLine = goalLineButton(board, state.plans.active?.goal);
  // Review in Needs you and the goal line both open the goal drawer, its decision in the footer.
  for (const opener of [attentionReview, goalLine]) {
    await opener.press("Enter");
    await drawer.waitFor();
    assert.equal(await board.locator("#board-drawer-title").textContent(), state.plans.active.goal);
    const approve = footer.getByRole("button", { name: "Approve revision 4", exact: true });
    await approve.focus();
    await page.keyboard.press("Escape");
    await drawer.waitFor({ state: "hidden" });
    assert(await opener.evaluate((node) => node === document.activeElement));
  }
  // The in-Work plan panel is gone.
  assert.equal(await board.getByRole("button", { name: "Hide plan details", exact: true }).count(), 0);
  assert.equal(await board.getByRole("region", { name: "Goal details", exact: true }).count(), 0);
  await attentionReview.press("Enter");
  const task = drawer.getByRole("button", { name: "Build release", exact: true });
  await task.press("Enter");
  await drawer.getByRole("button", { name: "Back to plan", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await attentionReview.evaluate((node) => node === document.activeElement));
});

test("board_revision_review keeps the decision reachable while reading an offline writer's plan", async (t) => {
  const { page, state, calls } = await start(t);
  const { plan } = setupAttentionFixture(state);
  plan.tasks[0].spec.done_when = Array.from({ length: 28 }, (_, i) => "Check release target " + (i + 1)).join("\n");
  plan.tasks[0].spec.expected_outputs = ["release.log"];
  await page.setViewportSize({ width: 390, height: 420 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "Review", exact: true }).press("Enter");
  // Review opens the goal drawer; a task's goal opens its details with the decisions kept below.
  const review = board.getByRole("dialog", { name: "Details", exact: true });
  const pill = review.locator("#board-drawer-pill");
  await pill.getByText("Revision 4 awaits you", { exact: true }).waitFor();
  const writer = review.locator(".board-goal-table").getByRole("button", { name: "Build release", exact: true });
  await writer.press("Enter");
  const artifact = review.getByText("release.log", { exact: true });
  await artifact.scrollIntoViewIfNeeded();
  const approve = review.getByRole("button", { name: "Approve revision 4", exact: true });
  const button = await approve.boundingBox();
  assert(button.y >= 0 && button.y + button.height <= 420, JSON.stringify(await approve.evaluate((node) => {
    const ancestors = [];
    for (let child = node; child; child = child.parentElement) {
      const current = child.getBoundingClientRect();
      ancestors.push([child.id || child.className || child.tagName, current.y, current.height, getComputedStyle(child).overflowY]);
    }
    return ancestors;
  })));

  await review.getByRole("button", { name: "Send back…", exact: true }).press("Enter");
  const feedback = board.getByLabel("Feedback", { exact: true });
  await feedback.fill("Review the offline assignment before starting");
  plan.revision += 1;
  await refreshAttentionFixture(page);
  await board.getByRole("button", { name: "Send back", exact: true }).last().press("Enter");
  const stale = board.getByRole("region", { name: "Send back revision 4", exact: true });
  await stale.getByText("The plan revision changed. Review the latest plan before continuing.", { exact: true }).waitFor();
  assert.equal(await feedback.inputValue(), "Review the offline assignment before starting");
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply"));
  // Back returns to the writer's details in the goal drawer, its decisions now on revision 5.
  await stale.getByRole("button", { name: "Back", exact: true }).press("Enter");
  await review.getByRole("button", { name: "Approve revision 5", exact: true }).waitFor();
  await review.getByRole("button", { name: "Send back…", exact: true }).press("Enter");
  assert.equal(await feedback.inputValue(), "Review the offline assignment before starting");

});

test("Agent Board restores approval focus only when the inspector still owns it", async (t) => {
  for (const moveFocus of [false, true]) {
    const { page, state, calls } = await start(t);
    setupAttentionFixture(state);
    let release;
    const held = new Promise((resolve) => { release = resolve; });
    t.after(release);
    state.agentAfterRequest = ({ action }) => action === "agent.approve" ? held : undefined;
    await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    await board.getByRole("button", { name: "Review task", exact: true }).press("Enter");
    const approve = board.getByRole("button", { name: "Approve task", exact: true });
    await approve.focus();
    const focused = (control) => control.evaluate((node) => node === document.activeElement);
    assert(await focused(approve));
    await page.keyboard.press("Enter");
    await poll(() => calls.some(({ request }) => request.action === "agent.approve"));
    // The goal line leads the header at every width.
    const refreshBoard = board.locator("#board-goal-line");
    if (moveFocus) {
      // Move focus to the header while the approval is still pending.
      await refreshBoard.focus();
      assert(await focused(refreshBoard));
    } else {
      assert(await focused(approve));
    }
    release();
    await board.getByText("Task approved.", { exact: true }).waitFor();
    await page.waitForFunction(() => !document.getElementById("agent-board").hasAttribute("aria-busy"));
    await board.getByRole("region", { name: "Task details", exact: true }).waitFor({ state: "hidden" });
    // Focus moves to the row after the approved one, as on the native board.
    const next = board.getByRole("button", { name: "Reconnect participant · worker", exact: true });
    assert(await focused(moveFocus ? refreshBoard : next));
  }
});

test("Agent Board conversation keeps keyboard focus in the box when the last agent disconnects", async (t) => {
  const { page, state } = await start(t);
  const lead = { name: "lead", pane: fixture.pane, online: true };
  state.board.orchestrator = lead.name;
  state.board.participants = [lead, { name: "worker", pane: secondPane, online: false }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const compose = board.getByRole("textbox", { name: "Message", exact: true });
  await compose.fill("@lead Are you there?");
  lead.online = false;
  await refreshAttentionFixture(page);
  await board.locator('[data-agent-card][data-focus-group="lead"]').getByRole("button", { name: "Reconnect · lead" })
    .waitFor();
  assert(await compose.evaluate((node) => node === document.activeElement));
  assert.equal(await compose.inputValue(), "@lead Are you there?");
  assert(await board.getByRole("button", { name: "Send message", exact: true }).isEnabled());
});

test("Agent Board explains managed claim blockers and keeps standalone work queued", async (t) => {
  const { page, state, calls } = await start(t);
  state.board.participants = [{ name: "worker", pane: fixture.pane, online: true }];
  state.board.tasks = [{
    id: "88888888-8888-4888-8888-888888888888", from: "lead", to: "worker",
    goal: "Check the output", done_when: "Record checks", artifacts: [], claimed: false,
  }];
  state.board.managed_busy = ["worker"];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // Claim next, and why it is missing, are in the agent's drawer.
  assert.equal(await board.getByRole("button", { name: /^Claim next/ }).count(), 0);
  await board.locator('[data-agent-card][data-focus-group="worker"]')
    .getByRole("button", { name: "Details · worker", exact: true }).click();
  const controls = board.getByRole("region", { name: "worker", exact: true });
  const blocked = controls.getByText("worker has a managed task to finish or recover.", { exact: true });
  const claim = controls.getByRole("button", { name: "Claim next", exact: true });
  const claimCalls = () => calls.filter(({ request }) => request.action === "agent.claim");
  await blocked.waitFor({ timeout: 3000 });
  assert.equal(await claim.count(), 0);

  delete state.board.managed_busy;
  await refreshAttentionFixture(page);
  await claim.waitFor();
  state.board.managed_busy = ["worker"];
  await claim.click();
  await blocked.waitFor();
  assert.equal(claimCalls().length, 0);

  delete state.board.managed_busy;
  await refreshAttentionFixture(page);
  await claim.waitFor();
  state.agentBeforeRequest = ({ action }) => {
    if (action === "agent.claim") state.board.managed_busy = ["worker"];
  };
  await claim.click();
  await board.getByText("No standalone task is ready to claim for worker.", { exact: true }).waitFor();
  await blocked.waitFor();
  assert.equal(claimCalls().length, 1);
  assert.equal(state.board.tasks[0].claimed, false);

  delete state.board.managed_busy;
  state.agentBeforeRequest = null;
  await refreshAttentionFixture(page);
  await claim.click();
  await board.getByText("Claimed Check the output.", { exact: true }).waitFor();
  assert.equal(claimCalls().length, 2);
});

test("Agent Board routes Needs you items to existing reviews", async (t) => {
  const { page, calls, state } = await start(t);
  const { plan } = setupAttentionFixture(state);
  await page.setViewportSize({ width: 320, height: 780 });
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const taskReview = attention.getByRole("button", { name: "Review task" });
  const revisionReview = attention.getByRole("button", { name: "Review", exact: true });
  const reconnect = attention.getByRole("button", { name: "Reconnect participant · worker", exact: true });
  const taskTitle = attention.getByRole("heading", { name: "Inspect standalone patch" });
  const taskReason = attention.getByText("From lead → worker", { exact: true });
  await taskReason.waitFor();
  const [title, reason, action] = await Promise.all([taskTitle.boundingBox(), taskReason.boundingBox(), taskReview.boundingBox()]);
  assert(title.y + title.height <= reason.y + 1);
  // At 320 px a row's two decisions wrap under its title and detail.
  assert(action.y >= reason.y + reason.height && action.x + action.width <= 320);
  assert.equal(await taskReview.evaluate((node) =>
    node.getAttribute("aria-describedby").split(" ").map((id) => document.getElementById(id)?.textContent).join(" ")),
  "Inspect standalone patch From lead → worker");
  const reconnectReason = attention.getByText("Offline · 2 active assignments", { exact: true });
  assert.equal(await reconnectReason.evaluate((node) => {
    const word = document.createRange();
    word.selectNodeContents(node);
    word.setStart(node.firstChild, node.textContent.lastIndexOf("assignments"));
    return word.getClientRects().length;
  }), 1, "the offline status keeps the word assignments together at 320px");
  const capture = process.env.DAEDALUS_BROWSER_CAPTURE_DIR;
  if (capture) {
    await page.emulateMedia({ colorScheme: "dark" });
    await board.screenshot({ path: join(capture, "browser-agent-board-attention.png") });
    await page.emulateMedia({ colorScheme: null });
  }
  await taskReview.click({ timeout: 3000 });
  const details = board.getByRole("region", { name: "Task details", exact: true });
  await details.getByText("Find the original patch", { exact: true }).waitFor();
  await details.getByRole("button", { name: "Close", exact: true }).click();
  assert(await taskReview.evaluate((button) => button === document.activeElement));

  // A revision opens the goal drawer on its plan, the decisions in the footer.
  await revisionReview.click();
  const goalPlan = board.getByRole("dialog", { name: "Details", exact: true });
  const closeGoal = goalPlan.getByRole("button", { name: "Close", exact: true });
  await goalPlan.locator("#board-drawer-footer").getByRole("button", { name: "Approve revision 4" }).waitFor();
  await goalPlan.locator(".board-goal-table").getByRole("button", { name: "Build release", exact: true }).click();
  await goalPlan.getByText("Release checks pass", { exact: true }).waitFor();
  await closeGoal.click();
  assert(await revisionReview.evaluate((button) => button === document.activeElement));

  assert.equal(await reconnect.count(), 1);
  await attention.getByText("2 active assignments", { exact: false }).waitFor();
  await reconnect.click();
  const reconnectForm = board.getByRole("region", { name: "Reconnect participant" });
  await reconnectForm.getByText(/Connect worker/).waitFor();
  state.board.tasks.pop();
  await refreshAttentionFixture(page);
  await page.locator("#board-attention-list").getByText("Offline · 1 active assignment", { exact: true }).waitFor({ state: "attached" });
  await reconnectForm.getByRole("button", { name: "Back", exact: true }).click();
  assert(await reconnect.evaluate((button) => button === document.activeElement));

  plan.status = "running";
  plan.tasks[0].status = "interrupted";
  plan.tasks[0].attempts = [{ id: "10300000-0000-4000-8000-000000000005", assignee: "worker",
    pane: secondPane, outcome: null, result: null }];
  state.plans.write_holds = [{ pane: secondPane, can_confirm: true }, { pane: spawnedPane, can_confirm: true }];
  await refreshAttentionFixture(page);
  const recovery = attention.getByRole("button", { name: "Review recovery" });
  await recovery.waitFor();
  // The writer hold follows the third row, so Needs you shows in full.
  await attention.getByRole("button", { name: /^Show all \d+$/ }).click();
  assert.equal(await recovery.count(), 1);
  assert.equal(await attention.getByRole("button", { name: "Confirm terminal stopped" }).count(), 1);
  assert.equal(await attention.getByText("Publish release", { exact: true }).count(), 0);
  // A recovery opens the goal drawer on the interrupted task.
  await recovery.click();
  await goalPlan.getByText(/Confirm that it stopped before recovering this task/).waitFor();
  assert.equal(await board.locator("#board-drawer-title").textContent(), "Build release");
  assert(await closeGoal.evaluate((button) => button === document.activeElement));
  await closeGoal.click();
  assert(await recovery.evaluate((button) => button === document.activeElement));

  await recovery.click();
  await goalPlan.getByRole("button", { name: "Back to plan", exact: true }).click();
  const publishDetails = goalPlan.locator(".board-goal-table").getByRole("button", { name: "Publish release", exact: true });
  await publishDetails.click();
  await goalPlan.getByText("Published", { exact: true }).waitFor();
  plan.tasks[0].status = "done";
  state.plans.write_holds.shift();
  await refreshAttentionFixture(page);
  await recovery.waitFor({ state: "hidden" });
  // The drawer stays on the task it shows while the recovery leaves Needs you.
  await goalPlan.getByText("Published", { exact: true }).waitFor();
  await closeGoal.click();

  await attention.getByRole("button", { name: "Confirm terminal stopped" }).click();
  const confirm = board.getByRole("region", { name: "Confirm terminal stopped" });
  await confirm.getByText("Confirm that the write process in terminal " + spawnedPane + " has stopped.").waitFor();
  await confirm.getByRole("button", { name: "Back", exact: true }).click();
  assert(await attention.getByRole("button", { name: "Confirm terminal stopped" })
    .evaluate((button) => button === document.activeElement));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply" || request.action === "agent.join"));

  async function showWriterHold(pane) {
    state.plans.write_holds[0] = { pane, can_confirm: false };
    // A refresh shares any in-flight plan read, which may already contain the previous hold.
    await page.evaluate(() => window.boardView.planRead);
    await refreshAttentionFixture(page);
  }
  await showWriterHold(spawnedPane);
  await attention.getByText(/Terminal unavailable/).waitFor();
  assert(await attention.getByRole("button", { name: "Open terminal" }).isDisabled());
  await showWriterHold(fixture.pane);
  await attention.getByRole("button", { name: "Open terminal" }).click();
  await board.waitFor({ state: "hidden" });
  assert(await page.locator("#terminals-view").isVisible());
});

test("Agent Board keeps attention focus during live changes", async (t) => {
  const { page, state } = await start(t);
  const { proposal, plan } = setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const revision = attention.getByRole("button", { name: "Review", exact: true });
  const taskReview = attention.getByRole("button", { name: "Review task" });
  await revision.waitFor({ timeout: 3000 });
  // Filtering the work to one agent leaves every decision in Needs you.
  await board.getByRole("button", { name: "Show tasks for lead", exact: true }).click();
  await board.getByText("Showing tasks for lead", { exact: true }).waitFor();
  await taskReview.waitFor();

  await revision.focus();
  state.board.proposals = [{ ...proposal, goal: "Inspect updated standalone patch" }];
  await refreshAttentionFixture(page);
  await attention.getByText("Inspect updated standalone patch", { exact: true }).waitFor();
  assert(await revision.evaluate((button) => button === document.activeElement));

  plan.revision = 5;
  await refreshAttentionFixture(page);
  await attention.getByText(/^Plan revision 5 · /).waitFor();
  assert.equal(await revision.evaluate((button) => button === document.activeElement), false);
  // The replaced revision's row is gone, so focus moves to the row after it.
  assert(await taskReview.evaluate((button) => button === document.activeElement));
  await revision.click();
  await board.getByRole("button", { name: "Approve revision 5" }).waitFor();
  await board.locator("#board-plan-overview").click();
  assert(await revision.evaluate((button) => button === document.activeElement));

  await taskReview.click();
  await board.getByRole("region", { name: "Task details" }).getByText("Find the original patch").waitFor();
  state.board.proposals = [];
  state.board.tasks = [];
  state.plans.active = null;
  await refreshAttentionFixture(page);
  await attention.waitFor({ state: "hidden" });
  await board.getByRole("button", { name: "Close", exact: true }).click();
  // With nothing left to decide, focus returns to the goal line.
  assert(await goalLineButton(board).evaluate((button) => button === document.activeElement));
});

test("Agent Board retains managed attention and focus during a failed plan refresh", async (t) => {
  const { page, state, calls } = await start(t);
  const { plan } = setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  const revision = attention.getByRole("button", { name: "Review", exact: true });
  // Review opens the goal drawer on Close; Close returns to Review.
  const collapse = board.locator("#board-plan-overview");
  await revision.click();
  assert(await collapse.evaluate((button) => button === document.activeElement));

  state.planReadError = "Plan read failed";
  plan.revision = 5;
  await refreshAttentionFixture(page);
  const warning = board.locator("#board-drawer-content").getByText("Could not refresh goal plans · Plan read failed", { exact: true });
  await warning.waitFor();
  await board.locator("#board-drawer-pill").getByText("Revision 4 awaits you", { exact: true }).waitFor();
  assert(await collapse.evaluate((button) => button === document.activeElement));
  const approve = board.getByRole("button", { name: "Approve revision 4", exact: true });
  const approvalSize = await approve.boundingBox();
  assert(approvalSize && approvalSize.height >= 29);
  await approve.click();
  await board.locator("#board-status").getByText("Plan read failed", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply"));
  await collapse.click();
  assert(await revision.evaluate((button) => button === document.activeElement),
    await page.evaluate(() => document.activeElement.outerHTML.slice(0, 160)));
  assert(await attention.getByText(/^Plan revision 4 · /).isVisible());
  assert(await attention.getByRole("button", { name: "Review task", exact: true }).isVisible());

  state.planReadError = "";
  await refreshAttentionFixture(page);
  await attention.getByText(/^Plan revision 5 · /).waitFor();
  await warning.waitFor({ state: "hidden" });
  await revision.click();
  await board.getByRole("button", { name: "Approve revision 5", exact: true }).waitFor();
});

test("Agent Board refreshes goal draft options once per workspace event", async (t) => {
  const { page, state } = await start(t);
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare the release");
  const calls = await page.evaluate(() => {
    const operation = boardView.operation;
    const refreshOptions = operation.refreshOptions;
    let calls = 0;
    operation.refreshOptions = () => {
      calls++;
      refreshOptions();
    };
    try {
      document.dispatchEvent(new CustomEvent("workbench:workspace", { detail: activeWorkspace }));
      return calls;
    } finally {
      operation.refreshOptions = refreshOptions;
    }
  });
  assert.equal(calls, 1);
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare the release");
});

test("Agent Board registers an existing terminal from a goal draft", async (t) => {
  const workspace = { ...userWorkspace, panes: [
    ...userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })),
    { ...userWorkspace.panes[0], id: spawnedPane, launch_preset: "Spare" },
  ] };
  const { page, calls, state } = await start(t, workspace);
  await page.setViewportSize({ width: 320, height: 780 });
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "reviewer", pane: secondPane, online: true },
  ];
  state.plans.lead = "planner";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const tasks = board.getByRole("region", { name: "Work", exact: true });
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const registration = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click({ timeout: 3000 });
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare release notes");
  await draft.getByRole("checkbox", { name: "reviewer" }).check();
  await draft.getByRole("button", { name: "Add an open terminal" }).click({ timeout: 3000 });
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Name", { exact: true }).fill("writer");
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  state.agentBeforeRequest = ({ action }) => action === "agent.join" ? "Registration failed temporarily" : null;
  await registration.getByRole("button", { name: "Add to board" }).click();
  await registration.getByText("Registration failed temporarily", { exact: true }).waitFor();
  assert.equal(await registration.getByLabel("Name", { exact: true }).inputValue(), "writer");
  assert.equal(await registration.getByLabel("Agent terminal").inputValue(), spawnedPane);
  await registration.getByRole("button", { name: "Back", exact: true }).click();
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare release notes");
  assert.equal(await draft.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  assert(await draft.getByRole("checkbox", { name: "reviewer" }).isChecked());

  let rejectBoardRead = false;
  state.agentBeforeRequest = ({ action }) => action === "agent.board" && rejectBoardRead ? "Board refresh failed" : null;
  state.agentAfterRequest = ({ action }) => { if (action === "agent.join") rejectBoardRead = true; };
  await draft.getByRole("button", { name: "Add an open terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Name", { exact: true }).fill("writer");
  let releasePlanRead;
  const oldPlanRead = new Promise((resolve) => { releasePlanRead = resolve; });
  t.after(releasePlanRead);
  let oldPlanRequested = false;
  state.afterPlanRead = async () => {
    if (oldPlanRequested) return;
    oldPlanRequested = true;
    await oldPlanRead;
  };
  await refreshAttentionFixture(page);
  await poll(() => oldPlanRequested);
  await registration.getByRole("button", { name: "Add to board" }).click();
  await board.getByText(/registered.*could not refresh/).waitFor();
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Prepare release notes");
  assert.equal(await draft.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  assert(await draft.getByRole("checkbox", { name: "reviewer" }).isChecked());
  assert.equal(await draft.getByRole("checkbox", { name: "writer" }).count(), 0);
  releasePlanRead();
  const writerChoice = draft.getByRole("checkbox", { name: "writer" });
  await writerChoice.waitFor({ timeout: 3000 });
  assert.equal(await writerChoice.isChecked(), false);
  assert.equal(calls.filter(({ request }) => request.command?.kind === "create").length, 0);
  assert.equal(calls.filter(({ request }) => request.action === "agent.join").length, 2);
  assert.equal(state.board.participants.filter(({ name }) => name === "writer").length, 1);
  rejectBoardRead = false;
  await clickRefresh(board);
  await board.getByText("Board refreshed. Check the current assignments before taking another action.").waitFor();
  await draft.getByRole("button", { name: "Back", exact: true }).click();
  await board.locator('[data-agent-card][data-focus-group="writer"]').waitFor();
  await board.getByRole("button", { name: "New goal", exact: true }).click();
  await draft.getByLabel("Goal", { exact: true }).fill("Prepare release notes");
  await draft.getByLabel("Lead", { exact: true }).selectOption("writer");
  await draft.getByRole("checkbox", { name: "reviewer" }).check();
  await draft.getByRole("button", { name: "Create goal" }).click();

  // The created goal opens in the goal drawer, offering its lead's terminal and brief.
  const goalDrawer = board.getByRole("dialog", { name: "Details", exact: true });
  const leadBrief = goalDrawer.getByRole("button", { name: "Copy lead brief" });
  await leadBrief.waitFor();
  const created = calls.find(({ request }) => request.command?.kind === "create").request;
  assert.match(created.command.plan_id, uuid);
  assert.deepEqual(created.command.team, ["reviewer"]);
  assert.equal(created.command.lead, "writer");
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Prepare release notes");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await leadBrief.click();
  await board.getByText("Lead brief copied.", { exact: true }).waitFor();
  const copied = await page.evaluate(() => navigator.clipboard.readText());
  assert(copied.includes("Prepare release notes"));
  assert(copied.includes(created.command.plan_id));
  assert(copied.includes("daedalus-ctl agent plan status --workspace " + fixture.workspace));
  assert.equal(await tasks.getByRole("button", { name: "Copy lead brief" }).count(), 0);
  await goalDrawer.getByRole("button", { name: "Open lead terminal" }).click();
  await board.waitFor({ state: "hidden" });
  await poll(() => calls.some(({ request }) => request.pane_id === spawnedPane && request.action === "terminal.updates"));
});

test("Agent Board retains a goal draft when its roster or active goal changes", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state, calls } = await start(t, workspace);
  await page.setViewportSize({ width: 1440, height: 900 });
  const nextWorkspace = { ...workspace, id: "10300000-0000-4000-8000-000000000006", name: "Other workspace",
    panes: [{ ...workspace.panes[0], id: spawnedPane, workspace_id: "10300000-0000-4000-8000-000000000006" }] };
  state.workspaces = [workspace, nextWorkspace];
  let releaseJoin;
  const joinPending = new Promise((resolve) => { releaseJoin = resolve; });
  t.after(releaseJoin);
  state.agentAfterRequest = async ({ action, workspace_id }) => {
    if (action === "agent.join" && workspace_id === fixture.workspace) await joinPending;
  };
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const newGoal = board.getByRole("button", { name: "New goal", exact: true });
  const draft = board.getByRole("region", { name: "New goal", exact: true });
  const registration = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await newGoal.click({ timeout: 3000 });
  await draft.getByLabel("Goal", { exact: true }).fill("Original draft");
  assert(await newGoal.isVisible());
  await newGoal.evaluate((button) => button.click());
  assert.equal(await draft.getByLabel("Goal", { exact: true }).inputValue(), "Original draft");
  await draft.getByRole("button", { name: "Add an open terminal" }).click({ timeout: 3000 });
  await registration.getByLabel("Agent terminal").selectOption(fixture.pane);
  await registration.getByLabel("Name", { exact: true }).fill("original-lead");
  await registration.getByRole("button", { name: "Add to board" }).click();
  await poll(() => state.board.participants.some(({ name }) => name === "original-lead"));
  assert(await newGoal.isVisible());
  await newGoal.evaluate((button) => button.click());
  assert.equal(await registration.getByLabel("Name", { exact: true }).inputValue(), "original-lead");
  const reply = page.waitForResponse((response) => response.url().endsWith("/agent.join"));
  await page.getByTestId("workspace-" + nextWorkspace.id).click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, "Other workspace");
  await newGoal.click();
  const goal = draft.getByLabel("Goal", { exact: true });
  const lead = draft.getByLabel("Lead", { exact: true });
  await goal.fill("Different workspace draft");
  releaseJoin();
  await reply;
  assert.equal(await goal.inputValue(), "Different workspace draft");
  assert.equal(await lead.inputValue(), "");
  assert.equal(await draft.getByRole("option", { name: "original-lead" }).count(), 0);
  await draft.getByRole("button", { name: "Add an open terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(spawnedPane);
  await registration.getByLabel("Name", { exact: true }).fill("other-lead");
  await registration.getByRole("button", { name: "Add to board" }).click();
  await draft.getByRole("option", { name: "other-lead", exact: true }).waitFor({ state: "attached" });
  assert.equal(await goal.inputValue(), "Different workspace draft");
  assert.equal(await lead.inputValue(), "");
  assert(await draft.getByRole("button", { name: "Create goal" }).isDisabled());
  await lead.selectOption("other-lead");
  assert(await draft.getByRole("button", { name: "Create goal" }).isEnabled());

  await page.getByTestId("workspace-" + workspace.id).click();
  await page.waitForFunction((name) => document.getElementById("workspace-name").textContent === name, workspace.name);
  await newGoal.click();
  await goal.fill("Draft through concurrent changes");
  await draft.getByRole("button", { name: "Add an open terminal" }).click();
  await registration.getByLabel("Agent terminal").selectOption(secondPane);
  await registration.getByLabel("Name", { exact: true }).fill("new-lead");
  await registration.getByRole("button", { name: "Add to board" }).click();
  await draft.getByRole("option", { name: "new-lead", exact: true }).waitFor({ state: "attached" });
  assert.equal(await lead.inputValue(), "original-lead");
  await lead.selectOption("new-lead");
  await draft.getByRole("checkbox", { name: "original-lead" }).check();
  state.board.participants.find(({ name }) => name === "new-lead").online = false;
  await refreshAttentionFixture(page);
  await draft.getByText("new-lead is offline. Update your goal roles to continue.", { exact: true }).waitFor();
  assert.equal(await lead.inputValue(), "new-lead");
  assert(await draft.getByRole("checkbox", { name: "original-lead" }).isChecked());
  const submit = draft.getByRole("button", { name: "Create goal" });
  assert.equal(await submit.isDisabled(), true);

  state.board.participants.find(({ name }) => name === "new-lead").online = true;
  state.plans.active = {
    id: "10300000-0000-4000-8000-000000000007", goal: "Competing goal", status: "waiting_for_plan",
    lead: "original-lead", team: [], revision: 0, tasks: [],
  };
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor();
  assert.equal(await goal.inputValue(), "Draft through concurrent changes");
  assert.equal(await submit.isDisabled(), true);
  assert.equal(calls.filter(({ request }) => request.command?.kind === "create").length, 0);

  const competingPlan = state.plans.active;
  state.plans.active = null;
  state.nextCreatePlan = competingPlan;
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor({ state: "hidden" });
  await submit.click();
  await draft.getByText(/another goal is active/i).waitFor();
  assert.equal(await goal.inputValue(), "Draft through concurrent changes");
  assert.equal(await lead.inputValue(), "new-lead");
  assert(await draft.getByRole("checkbox", { name: "original-lead" }).isChecked());
  assert.equal(await board.getByRole("button", { name: "Copy lead brief" }).count(), 0);

  state.plans.active = null;
  await refreshAttentionFixture(page);
  await draft.getByText(/another goal is active/i).waitFor({ state: "hidden" });
  await submit.click();
  await board.getByRole("button", { name: "Copy lead brief" }).waitFor();
  const planIds = calls.filter(({ request }) => request.command?.kind === "create").map(({ request }) => request.command.plan_id);
  assert.equal(planIds.length, 2);
  assert.equal(planIds[0], planIds[1]);
});

for (const scenario of ["matching goal", "closed goal", "competing goal", "replaced draft", "registration before loss", "registration after loss"]) {
  test(`Agent Board refreshes a goal after a lost Create reply with a ${scenario}`, async (t) => {
    const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
    const { page, state, calls } = await start(t, workspace);
    state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
    const nested = scenario.startsWith("registration");
    let allowReplyLoss;
    const delivery = new Promise((resolve) => { allowReplyLoss = resolve; });
    t.after(allowReplyLoss);
    let committedGoal;
    await page.route("**/api/v2/actions/agent.plan.apply", async (route) => {
      const response = await route.fetch();
      assert(response.ok());
      committedGoal = state.plans.active;
      // Keep the committed goal out of reads until the test publishes its chosen snapshot.
      state.plans.active = null;
      if (scenario === "registration before loss") await delivery;
      await route.abort("failed");
    });
    await page.getByRole("button", { name: "Agent Board", exact: true }).click();
    const board = page.getByRole("region", { name: "Agent Board", exact: true });
    const newGoal = board.getByRole("button", { name: "New goal", exact: true });
    const draft = board.getByRole("region", { name: "New goal", exact: true });
    const goal = draft.getByLabel("Goal", { exact: true });
    const submit = draft.getByRole("button", { name: "Create goal", exact: true });
    const brief = board.getByRole("button", { name: "Copy lead brief", exact: true });
    const registration = board.getByRole("region", { name: "Add an open terminal", exact: true });
    const registrationName = registration.getByLabel("Name", { exact: true });
    const register = draft.getByRole("button", { name: "Add an open terminal", exact: true });
    await newGoal.click();
    await goal.fill("Prepare handoff after a lost reply");
    await submit.click();
    if (scenario === "registration before loss") {
      await poll(() => Boolean(committedGoal));
      await register.click();
      allowReplyLoss();
    }
    await board.getByText(/daemon did not confirm the action/i).waitFor();
    if (scenario === "registration after loss") await register.click();
    if (nested) await registrationName.fill("Keep this registration open");
    const creates = () => calls.filter(({ request }) => request.command?.kind === "create");
    assert.equal(creates().length, 1);
    assert.equal(creates()[0].request.command.plan_id, committedGoal.id);

    if (scenario === "replaced draft") {
      await draft.getByRole("button", { name: "Back", exact: true }).click();
      await newGoal.click();
      await goal.fill("Keep this replacement draft");
    }
    if (scenario === "closed goal") {
      state.plans.history = [{ ...committedGoal, status: "cancelled", cancellation_reason: "Work already handled" }];
    } else {
      state.plans.active = scenario === "competing goal"
        ? { ...committedGoal, id: "10300000-0000-4000-8000-000000000020", goal: "A different goal" }
        : committedGoal;
    }
    if (scenario === "registration before loss") await refreshAttentionFixture(page);
    else await clickRefresh(board);

    if (nested) {
      await goalLineButton(board, committedGoal.goal).waitFor({ state: "attached" });
      assert.equal(await registrationName.inputValue(), "Keep this registration open");
      assert.equal(await brief.count(), 0);
      await registration.getByRole("button", { name: "Back", exact: true }).click();
    }
    if (scenario === "closed goal") {
      await draft.waitFor({ state: "hidden" });
      await board.getByText("Goal was submitted and is now cancelled.", { exact: true }).waitFor();
      const historicalGoal = board.getByRole("dialog", { name: "Details", exact: true });
      await historicalGoal.getByText("Reason · Work already handled", { exact: true }).waitFor();
      assert.equal(await page.evaluate(() => document.activeElement.textContent), committedGoal.goal);
      assert.equal(await brief.count(), 0);
    } else if (scenario === "matching goal" || nested) {
      await draft.waitFor({ state: "hidden", timeout: 3000 });
      await brief.waitFor();
      assert(await board.getByRole("button", { name: "Open lead terminal", exact: true }).isVisible());
      assert.equal(await page.evaluate(() => document.activeElement.textContent), committedGoal.goal);
      if (scenario === "registration before loss") await board.getByText("Goal submitted.", { exact: true }).waitFor({ timeout: 3000 });
      await refreshAttentionFixture(page);
      assert.equal(await brief.count(), 1);
    } else {
      await draft.getByText(/another goal is active/i).waitFor();
      assert.equal(await goal.inputValue(), scenario === "replaced draft" ? "Keep this replacement draft" : committedGoal.goal);
      assert(await submit.isDisabled());
      assert.equal(await brief.count(), 0);
    }
    assert.equal(creates().length, 1);
  });
}

test("Agent Board Goals updates setup when an unbound Agent terminal exits", async (t) => {
  const { page, state } = await start(t);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await goalLineButton(board).click();
  const plans = board.getByRole("region", { name: "Goal plan", exact: true });
  const newGoal = plans.getByRole("button", { name: "New goal", exact: true });
  await newGoal.waitFor();
  state.workspace = {
    ...state.workspace,
    panes: state.workspace.panes.map((pane) => pane.id === fixture.pane
      ? { ...pane, status: { exited: { code: 0 } } } : pane),
  };
  await page.evaluate(() => refreshWorkspace(true));
  await newGoal.waitFor({ state: "hidden" });
  await plans.getByRole("button", { name: "Open an Agent", exact: true }).click();
  await page.locator("#pane-dialog").waitFor();
  assert.equal(await page.locator("#pane-role").inputValue(), "agent");
});

test("Agent Board keeps standalone coordination available when the daemon lacks goal plans", async (t) => {
  const { page, calls, state } = await start(t);
  state.planUnsupported = true;
  state.board.participants = [{ name: "lead", pane: fixture.pane, online: true }];
  state.board.orchestrator = "lead";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByText("Goal plans are unavailable.", { exact: true }).waitFor();
  assert.equal(await board.getByRole("button", { name: "New goal", exact: true }).isVisible(), false);
  await board.getByRole("button", { name: "Propose task", exact: true }).click();
  const dispatch = board.getByRole("region", { name: "Propose task", exact: true });
  await dispatch.getByLabel("Recipient").selectOption("lead");
  await dispatch.getByLabel("Goal").fill("Standalone task");
  await dispatch.getByLabel("Done when").fill("Result available");
  await dispatch.getByRole("button", { name: "Propose task", exact: true }).click();
  await reviewTask(page, board, "Standalone task").waitFor();
  assert.equal(calls.find(({ request }) => request.action === "agent.plan.get").request_id, null);
});

test("Agent Board creates goals and refreshes a stale proposal before approval", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
    { name: "reviewer", pane: replacementPane, online: true },
    { name: "offline", pane: spawnedPane, online: false },
  ];
  state.board.orchestrator = "builder";
  state.plans.lead = "planner";
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.getByRole("button", { name: "New goal", exact: true }).click({ timeout: 3000 });
  const create = board.getByRole("region", { name: "New goal", exact: true });
  await create.getByLabel("Goal", { exact: true }).fill("Prepare a verified patch");
  assert.equal(await create.getByLabel("Lead", { exact: true }).inputValue(), "planner");
  const builder = create.getByRole("checkbox", { name: "builder", exact: true });
  const reviewer = create.getByRole("checkbox", { name: "reviewer", exact: true });
  const row = (checkbox) => checkbox.locator("..").boundingBox();
  const [builderRow, reviewerRow] = await Promise.all([row(builder), row(reviewer)]);
  assert.deepEqual([builderRow.height, reviewerRow.height, reviewerRow.y - builderRow.y - builderRow.height], [29, 29, 4]);
  const touch = await page.context().newCDPSession(page);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  assert.deepEqual([(await row(builder)).height, (await row(reviewer)).height], [44, 44]);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await touch.detach();
  assert(await builder.isChecked());
  assert(await reviewer.isChecked());
  assert.equal(await create.getByRole("checkbox", { name: "planner", exact: true }).count(), 0);
  assert.equal(await create.getByRole("checkbox", { name: "offline", exact: true }).count(), 0);
  await reviewer.uncheck();
  state.board.participants.find(({ name }) => name === "offline").online = true;
  await refreshAttentionFixture(page);
  const newlyOnline = create.getByRole("checkbox", { name: "offline", exact: true });
  await newlyOnline.waitFor();
  assert(await builder.isChecked());
  assert(!(await reviewer.isChecked()));
  assert(!(await newlyOnline.isChecked()));
  await create.getByRole("button", { name: "Create goal" }).click();
  await board.getByText("Waiting for plan", { exact: true }).waitFor();
  const created = calls.find(({ request }) => request.command?.kind === "create").request;
  assert.equal(created.workspace_id, fixture.workspace);
  assert.match(created.command.plan_id, uuid);
  assert.deepEqual(created.command.team, ["builder"]);
  // The created goal opens in the goal drawer, with the lead's command beside its Agent CLI.
  await board.locator("#board-drawer-content").getByText("Lead checks the goal with", { exact: false }).waitFor();
  await board.locator("#board-plan-overview").click();

  await page.setViewportSize({ width: 390, height: 640 });
  const build = {
    spec: { id: "build", assignee: "builder", goal: "Build patch", done_when: "Checks pass",
      dependencies: [], access: "write", expected_outputs: ["Patch commit"] },
    status: "waiting_on_prerequisites", attempts: [], recoveries: [],
  };
  const review = {
    spec: { id: "review", assignee: "planner", goal: "Review patch", done_when: "Record verdict",
      dependencies: ["build"], access: "read", expected_outputs: ["Verdict"] },
    status: "waiting_on_prerequisites", attempts: [], recoveries: [],
  };
  Object.assign(state.plans.active, { revision: 1, status: "awaiting_approval", tasks: [build, review] });
  state.eventGap = true;
  const attention = board.getByRole("region", { name: "Needs you", exact: true });
  // Review opens the goal drawer on the plan, focus on Close.
  await attention.getByRole("button", { name: "Review", exact: true }).click();
  const planDetails = board.locator("#board-plan-overview");
  assert(await planDetails.evaluate((button) => button === document.activeElement));
  await planDetails.click();
  // The goal line opens the goal drawer on the plan; a task's goal opens its details.
  await goalLineButton(board, state.plans.active?.goal).click();
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  const buildDetails = drawer.getByRole("button", { name: "Build patch", exact: true });
  const reviewDetails = drawer.getByRole("button", { name: "Review patch", exact: true });
  const backToPlan = drawer.getByRole("button", { name: "Back to plan", exact: true });
  await buildDetails.click();
  await board.getByText("Patch commit", { exact: true }).waitFor();
  await backToPlan.click();
  await reviewDetails.click();
  await board.getByText("Record verdict", { exact: true }).waitFor();
  assert.equal(await board.getByText("Patch commit", { exact: true }).count(), 0);
  await backToPlan.click();
  await drawer.getByRole("button", { name: "Send back…", exact: true }).click();
  const feedback = board.getByRole("region", { name: "Send back revision 1", exact: true });
  await feedback.getByLabel("Feedback").fill("Include a second check");
  await feedback.getByRole("button", { name: "Send back" }).click();
  await board.locator("#board-drawer-content").getByText("Include a second check", { exact: false }).waitFor();
  Object.assign(state.plans.active, { revision: 2, status: "awaiting_approval", feedback: null });
  state.eventGap = true;
  await board.getByRole("button", { name: "Approve revision 2" }).waitFor();
  state.nextApprovalRevision = { revision: 3, tasks: [
    { ...build, spec: { ...build.spec, done_when: "Both checks pass" } }, review,
  ] };
  await board.getByRole("button", { name: "Approve revision 2" }).click();
  await board.getByRole("button", { name: "Approve revision 3" }).waitFor();
  await buildDetails.click();
  await board.getByText("Both checks pass", { exact: true }).waitFor();
  assert.equal(state.plans.active.approval, null);
  await backToPlan.click();
  await board.getByRole("button", { name: "Approve revision 3" }).click();
  await board.locator("#board-drawer-pill").getByText("Running", { exact: true }).waitFor();
  assert.deepEqual(calls.filter(({ request }) => request.command?.kind === "approve")
    .map(({ request }) => request.command.revision), [2, 3]);
  await board.getByRole("button", { name: "Teammate · builder · Open pane", exact: true }).click();
  await board.waitFor({ state: "hidden" });
  await poll(() => calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  // The goal drawer covers the conversation; closed, the box sends from the person.
  await board.locator("#board-goal-line").click();
  await drawer.waitFor();
  await drawer.getByRole("button", { name: "Close", exact: true }).click();
  await drawer.waitFor({ state: "hidden" });
  const conversation = board.getByRole("region", { name: "Conversation", exact: true });
  await conversation.getByRole("textbox", { name: "Message", exact: true }).fill("@builder The approved revision is ready");
  await conversation.getByRole("button", { name: "Send message", exact: true }).click();
  await conversation.getByRole("log").getByText("The approved revision is ready", { exact: true }).waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "agent.send").request, {
    action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "builder",
    text: "The approved revision is ready",
  });
});

test("Agent Board recovers a blocked write while another task uses the same pane", async (t) => {
  const { page, calls, state } = await start(t, userWorkspace);
  const { plan } = setupAttentionFixture(state);
  state.board.proposals = [];
  state.board.tasks = [];
  state.board.participants[1].online = true;
  plan.status = "running";
  const [blocked, running] = plan.tasks;
  blocked.status = "blocked";
  blocked.attempts = [{ id: "10300000-0000-4000-8000-000000000005", assignee: "worker", pane: secondPane,
    outcome: "blocked", result: { summary: "Missing input", artifacts: [] } }];
  running.status = "running";
  running.spec = { ...running.spec, dependencies: [], access: "write", assignee: "worker" };
  running.attempts = [{ id: "10300000-0000-4000-8000-000000000006", assignee: "worker", pane: secondPane,
    outcome: null, result: null }];
  state.plans.write_holds = [{ pane: secondPane, can_confirm: false }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const attention = page.locator("#board-attention-list");
  const recovery = attention.getByRole("button", { name: "Review recovery" });
  await recovery.waitFor();
  assert.equal(await attention.getByText(/Previous write terminal/).count(), 0);
  await recovery.click();
  const drawer = page.getByRole("dialog", { name: "Details", exact: true });
  assert(await drawer.getByRole("button", { name: "Reassign" }).isEnabled());
  await drawer.getByRole("button", { name: "Retry" }).click();
  const retry = page.getByRole("region", { name: "Retry task", exact: true });
  await retry.getByRole("button", { name: "Retry" }).click();
  await page.getByText("Task returned to the claim queue.").waitFor();
  assert.deepEqual(calls.find(({ request }) => request.command?.kind === "recover").request.command, {
    kind: "recover", plan_id: plan.id, task_id: blocked.spec.id, attempt_id: blocked.attempts[0].id,
    assignee: null, confirm_stopped: false,
  });
});

test("Agent Board retains task details and requires confirmation to recover an uncertain write", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, calls, state } = await start(t, workspace);
  await page.setViewportSize({ width: 390, height: 780 });
  state.board.participants = [
    { name: "planner", pane: fixture.pane, online: true },
    { name: "builder", pane: secondPane, online: true },
  ];
  const planId = "88888888-8888-4888-8888-888888888888";
  const attemptId = "99999999-9999-4999-8999-999999999999";
  state.plans.active = {
    id: planId, lead: "planner", team: ["builder"], goal: "Ship verified patch", status: "running", revision: 2,
    approval: { revision: 2, origin: "http" }, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "prepare", goal: "Prepare patch", assignee: "planner", access: "read",
        done_when: "Collect evidence", dependencies: [], expected_outputs: [] },
      status: "done", recoveries: [], attempts: [{
        id: "77777777-7777-4777-8777-777777777777", assignee: "planner", pane: fixture.pane, outcome: "completed",
        result: { summary: "Evidence attached", artifacts: [{ kind: "git_commit", value: "abcdef1" }] },
      }],
    }, {
      spec: { id: "build", goal: "Build patch", assignee: "builder", access: "write",
        done_when: "Checks pass", dependencies: ["prepare"], expected_outputs: ["Patch commit"] },
      status: "interrupted", recoveries: [], attempts: [{
        id: attemptId, assignee: "builder", pane: secondPane, outcome: null, result: null,
      }],
    }, {
      spec: { id: "review", goal: "Review patch", assignee: "planner", access: "read",
        done_when: "Record verdict", dependencies: ["build"], expected_outputs: [] },
      status: "waiting_on_prerequisites", attempts: [], recoveries: [],
    }],
  };
  state.plans.write_holds = [{ pane: secondPane, can_confirm: false }];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  // Work has no plan panel of its own: the goal line opens the plan in the goal drawer.
  assert.equal(await board.getByRole("button", { name: "View plan details" }).count(), 0);
  await goalLineButton(board, "Ship verified patch").click();
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await drawer.locator("#board-drawer-title").getByText("Ship verified patch", { exact: true }).waitFor();
  assert.equal(await board.locator("#board-columns").isVisible(), false);
  assert.equal(await board.evaluate((dialog) => dialog.scrollWidth <= dialog.clientWidth), true);
  const details = drawer.locator(".board-goal-table").getByRole("button", { name: "Build patch", exact: true });
  await details.focus();
  await page.keyboard.press("Enter");
  await drawer.locator("#board-drawer-title").getByText("Build patch", { exact: true }).waitFor();
  await board.getByRole("heading", { name: "Prerequisite results" }).waitFor();
  await board.getByText("abcdef1", { exact: true }).waitFor();
  await board.getByText("Stop the previous write terminal", { exact: false }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Reassign" }).isDisabled(), true);

  state.plans.write_holds[0].can_confirm = true;
  state.eventGap = true;
  await board.getByRole("button", { name: "Reassign" }).and(board.locator(":enabled")).waitFor();
  await board.getByRole("button", { name: "Reassign" }).click();
  const recover = board.getByRole("region", { name: "Reassign task", exact: true });
  await recover.getByRole("button", { name: "Reassign" }).click();
  assert(!calls.some(({ request }) => request.command?.kind === "recover"));
  const touch = await page.context().newCDPSession(page);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  const confirmStopped = recover.getByRole("checkbox", { name: /confirm the previous write terminal/ });
  assert((await confirmStopped.locator("..").boundingBox()).height >= 44);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await confirmStopped.check();
  await recover.getByRole("button", { name: "Reassign" }).click();
  await board.getByText("Task reassigned.").waitFor();
  assert.deepEqual(calls.find(({ request }) => request.action === "agent.plan.apply" &&
    request.command?.kind === "recover").request.command, {
    kind: "recover", plan_id: planId, task_id: "build", attempt_id: attemptId, assignee: "planner", confirm_stopped: true,
  });

  await drawer.getByRole("button", { name: "Back to plan", exact: true }).click();
  await board.getByRole("button", { name: "Teammate · builder · Open pane" }).click();
  await board.waitFor({ state: "hidden" });
  await poll(() => calls.some(({ request }) => request.action === "terminal.updates" && request.pane_id === secondPane));
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await goalLineButton(board, "Ship verified patch").click();
  await drawer.getByRole("button", { name: "Cancel plan" }).click();
  const cancel = board.getByRole("region", { name: "Cancel plan", exact: true });
  await cancel.getByLabel("Reason").fill("Review follows in a successor goal");
  await cancel.getByRole("button", { name: "Cancel plan" }).click();
  // The cancelled goal is in the goal drawer's history; its plan opens in the drawer.
  await drawer.getByRole("button", { name: "History", exact: true }).click();
  await drawer.getByText("Reason · Review follows in a successor goal", { exact: true }).waitFor();
  await drawer.getByRole("button", { name: "View plan details · Ship verified patch", exact: true }).click();
  await drawer.locator("#board-drawer-title").getByText("Ship verified patch", { exact: true }).waitFor();
  await drawer.locator(".board-goal-table").getByRole("button", { name: "Prepare patch", exact: true }).click();
  await board.getByText("abcdef1", { exact: true }).waitFor();
  assert.equal(await board.getByRole("button", { name: "Cancel plan" }).count(), 0);
});

test("Agent Board shows goals in the goal drawer, not in Work", async (t) => {
  const workspace = { ...userWorkspace, panes: userWorkspace.panes.map((pane) => ({ ...pane, role: "agent" })) };
  const { page, state } = await start(t, workspace);
  await page.setViewportSize({ width: 1440, height: 900 });
  state.board.participants = [{ name: "planner", pane: fixture.pane, online: true }];
  state.board.orchestrator = "planner";
  const plan = (id, goal, status) => ({
    id, lead: "planner", team: [], goal, status, revision: 1, approval: null, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "draft", goal: "Draft notes", assignee: "planner", access: "read", done_when: "Notes exist",
        dependencies: [], expected_outputs: [] },
      status: status === "running" ? "ready" : "done", attempts: [], recoveries: [],
    }],
  });
  state.plans.active = { ...plan("88888888-8888-4888-8888-000000000101", "Write release notes", "awaiting_approval"),
    previous_tasks: [] };
  state.plans.history = [plan("88888888-8888-4888-8888-000000000102", "Ship the last release", "completed")];
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const work = board.getByRole("region", { name: "Work", exact: true });
  await goalLineButton(board, "Write release notes").waitFor();
  // Work keeps its columns: no plan card, no plan details and no plan history of its own.
  for (const name of ["View plan details", "Review revision 1", "Plan history", "Hide plan details"]) {
    assert.equal(await work.getByRole("button", { name }).count(), 0, name);
  }
  assert.equal(await work.getByRole("region", { name: "Goal details" }).count(), 0);
  assert.equal(await work.getByRole("heading", { name: "Write release notes" }).count(), 0);
  // The goal drawer's history lists the goals; each opens its plan in the drawer.
  await goalLineButton(board, "Write release notes").click();
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await drawer.getByRole("button", { name: "History", exact: true }).click();
  await drawer.getByText("Recent goals", { exact: true }).waitFor();
  await drawer.getByRole("button", { name: "Review revision 1", exact: true }).click();
  await drawer.locator("#board-drawer-title").getByText("Write release notes", { exact: true }).waitFor();
  await drawer.getByRole("button", { name: "Approve revision 1", exact: true }).waitFor();
  await drawer.getByRole("button", { name: "History", exact: true }).click();
  await drawer.getByRole("button", { name: "View plan details · Ship the last release", exact: true }).click();
  const title = drawer.locator("#board-drawer-title");
  await title.getByText("Ship the last release", { exact: true }).waitFor();
  assert(await title.evaluate((node) => node === document.activeElement));
  // Escape closes the drawer and returns to the goal line.
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await goalLineButton(board, "Write release notes").evaluate((node) => node === document.activeElement));
});

test("Agent Board keeps a replaced Review drawer from returning focus to Needs you", async (t) => {
  const { page, state } = await start(t);
  setupAttentionFixture(state);
  await page.getByRole("button", { name: "Agent Board", exact: true }).press("Enter");
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await board.getByRole("button", { name: "Review", exact: true }).press("Enter");
  await drawer.waitFor();
  // Item 49: the goal table's mark column has a header of its own.
  const table = drawer.locator(".board-goal-table");
  const columns = await table.evaluate((node) => ({
    headers: node.tHead.rows[0].cells.length, row: node.tBodies[0].rows[0].cells.length,
    last: node.tHead.rows[0].cells[node.tHead.rows[0].cells.length - 1].textContent,
  }));
  assert.equal(columns.headers, columns.row);
  assert.equal(columns.last, "Change");
  // Another goal drawer replaces it (here through an agent's details), and closing that one
  // returns to the control that opened it.
  await board.locator('#board-agent-cards [data-focus-group="lead"] [data-focus-key="details"]').evaluate((node) => node.click());
  await drawer.waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  const goalLine = goalLineButton(board, state.plans.active.goal);
  await goalLine.press("Enter");
  await drawer.waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await goalLine.evaluate((node) => node === document.activeElement));
});
