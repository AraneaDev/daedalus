const assert = require("node:assert/strict");
const { test } = require("node:test");
const { captureBoardScene, missionScene } = require("./board-fixture.cjs");
const { fixture, poll, secondPane, clickRefresh, start, userWorkspace } = require("./fixture.cjs");
const copyFixture = require("../fixtures/agent-board-copy.json");
const { dialog_labels: teamLabels } = require("../fixtures/agent-team-copy.json");
const { board_mission_regions: mission } = require("../fixtures/workbench-ux-scenarios.json");

// The native frame's widths (`daedalus-ui` agent_board::mission): Team and Conversation for a
// Wide board of this width.
function wideColumns(boardWidth) {
  if (boardWidth >= 2000) return { team: 300, conversation: 440 };
  if (boardWidth >= 1300) return { team: 300, conversation: 380 };
  return { team: 260, conversation: 340 };
}

async function openMissionBoard(t, viewport) {
  const started = await start(t, userWorkspace);
  const { page, state } = started;
  const [lead, worker] = mission.seed.participants;
  state.board.orchestrator = lead;
  state.board.participants = [
    { name: lead, pane: fixture.pane, online: true },
    { name: worker, pane: secondPane, online: true },
  ];
  state.board.proposals = [{
    id: "40400000-0000-4000-8000-000000000001", from: lead, to: worker,
    goal: "Check the mission frame", done_when: "Every region shows", artifacts: [], claimed: false,
  }];
  await page.setViewportSize(viewport);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  await board.locator("#board-attention-list article").first().waitFor();
  return { ...started, board };
}

async function regionBoxes(board) {
  const regions = {};
  for (const name of mission.regions) {
    const region = board.getByRole("region", { name, exact: true });
    assert.equal(await region.count(), 1, name + " is one named region");
    regions[name] = await region.elementHandle();
  }
  // A resize can move the board between Playwright calls. Compare all regions in one layout.
  return board.evaluate((root, nodes) => {
    const boxes = {};
    for (const [name, node] of Object.entries(nodes)) {
      const rect = node.getBoundingClientRect();
      if (!root.contains(node) || !node.checkVisibility({ visibilityProperty: true }) || !rect.width || !rect.height) {
        throw new Error(name + " must be visible inside the board");
      }
      boxes[name] = rect.toJSON();
    }
    return boxes;
  }, regions);
}

test("Agent Board copy matches the shared board copy fixture", async (t) => {
  const { page } = await start(t, userWorkspace);
  const failures = await page.evaluate(async ({ cases, regions }) => {
    const copy = await import("/workbench-agent-board-copy.js");
    const { describeAgentEvent } = await import("/workbench-agent-conversation.js");
    const now = cases.now_ms;
    const failures = [];
    const check = (name, actual, expected) => {
      if (JSON.stringify(actual) !== JSON.stringify(expected)) failures.push({ name, actual, expected });
    };
    const each = (key, run) => cases[key].forEach((entry, index) => run(entry, key + "[" + index + "]"));
    each("age", (entry, name) => check(name, copy.age(now, entry.at_ms), entry.text));
    each("active_ago", (entry, name) => check(name, copy.activeAgo(now, entry.last_output_at), entry.text));
    each("clock", (entry, name) => check(name, copy.clock(entry.at_ms, entry.utc_offset_minutes), entry.text));
    each("client_mark", (entry, name) => check(name, copy.clientMark(entry.client), { mark: entry.mark, label: entry.label }));
    each("identity", (entry, name) => check(name, copy.identity(entry.participant), entry.text));
    each("card_state", (entry, name) => check(name, copy.cardState(entry.participant, entry.board, entry.timeline),
      { label: entry.label, tone: entry.tone }));
    each("role_line", (entry, name) => check(name, copy.roleLine(entry.participant, entry.board, entry.plan, now), entry.text));
    each("pills", (entry, name) => check(name, copy.pills(entry.participant), entry.pills));
    each("party", (entry, name) => check(name, copy.party(entry.name), entry.text));
    each("message_header", (entry, name) => check(name,
      copy.messageHeader(entry.at_ms, entry.from, entry.to, entry.utc_offset_minutes), entry.text));
    each("column_heading", (entry, name) => check(name, copy.columnHeading(entry.column, entry.count), entry.text));
    each("column_empty", (entry, name) => check(name, copy.columnEmpty(entry.column, entry.dispatch_label), entry.text));
    each("revision_changes", (entry, name) => check(name,
      copy.revisionChanges(entry.previous, entry.current, entry.previous_revision),
      { marks: entry.marks, summary: entry.summary }));
    each("revision_title", (entry, name) => check(name, copy.revisionTitle(entry.revision, entry.tasks, entry.lead), entry.text));
    each("proposal_detail", (entry, name) => check(name, copy.proposalDetail(entry.task, now), entry.text));
    each("waiting_title", (entry, name) => check(name, copy.waitingTitle(entry.name), entry.text));
    each("blocked_title", (entry, name) => check(name, copy.blockedTitle(entry.name), entry.text));
    each("asks_title", (entry, name) => check(name, copy.asksTitle(entry.name), entry.text));
    each("needs_heading", (entry, name) => check(name, copy.needsHeading(entry.count), entry.text));
    check("nothing_needs_you", copy.NOTHING_NEEDS_YOU, cases.nothing_needs_you);
    each("you_review_revision", (entry, name) => check(name, copy.youReviewRevision(entry.revision), entry.text));
    check("you_review_recovery", copy.YOU_REVIEW_RECOVERY, cases.you_review_recovery);
    each("setup_step", (entry, name) => check(name, copy.SETUP_STEPS[entry.step],
      { label: entry.label, detail: entry.detail }));
    each("request_reason", (entry, name) => check(name, copy.requestReason(entry.reason), entry.text));
    each("goal_line", (entry, name) => check(name, copy.goalLine(entry.plan), entry.text));
    each("team_heading", (entry, name) => check(name, copy.teamHeading(entry.board), entry.text));
    each("task_meta", (entry, name) => check(name, copy.taskMeta(entry.task, entry.stage, now), entry.text));
    each("fold_line", (entry, name) => check(name,
      copy.foldLine(entry.at_ms, entry.first, entry.more, entry.utc_offset_minutes, describeAgentEvent), entry.text));
    each("is_routine", (entry, name) => check(name, copy.isRoutine(entry.event), entry.routine));
    check("team_and_work_labels", copy.teamAndWorkLabels, cases.team_and_work_labels);
    each("show_tasks_for", (entry, name) => check(name, copy.showTasksFor(entry.name), entry.text));
    each("showing_tasks_for", (entry, name) => check(name, copy.showingTasksFor(entry.name), entry.text));
    each("show_all_needs", (entry, name) => check(name, copy.showAllNeeds(entry.count), entry.text));
    each("card_label", (entry, name) => check(name, copy.cardLabel(entry.name, entry.state, entry.identity), entry.text));
    each("after_task", (entry, name) => check(name, copy.afterTask(entry.number), entry.text));
    each("work_meta", (entry, name) => check(name, copy.workMeta(entry.name, entry.at_ms, now), entry.text));
    each("done_meta", (entry, name) => check(name, copy.doneMeta(entry.name, entry.at_ms, now), entry.text));
    each("blocked_detail", (entry, name) => check(name, copy.blockedDetail(entry.at_ms, now, entry.result), entry.text));
    each("asks_detail", (entry, name) => check(name, copy.asksDetail(entry.message, entry.at_ms, now), entry.text));
    each("live_line", (entry, name) => check(name, copy.liveLine(entry.last_line), entry.text));
    each("screen_line", (entry, name) => check(name, copy.screenLine(entry.last_line), entry.text));
    each("approve_revision", (entry, name) => check(name, copy.approveRevision(entry.revision), entry.text));
    each("team_refresh_failed", (entry, name) => check(name, copy.teamRefreshFailed(entry.error), entry.text));
    each("message_sent", (entry, name) => check(name, copy.messageSent(entry.to), entry.text));
    each("board_refresh_failed", (entry, name) => check(name, copy.boardRefreshFailed(entry.error), entry.text));
    each("worktrees_read_failed", (entry, name) => check(name, copy.worktreesReadFailed(entry.error), entry.text));
    check("another_workspace_uses_it", copy.ANOTHER_WORKSPACE_USES_IT, cases.another_workspace_uses_it);
    each("worktrees_kept", (entry, name) => check(name, copy.worktreesKept(entry.kept), entry.text));
    each("recovery_detail", (entry, name) => check(name,
      copy.recoveryDetail(entry.interrupted, entry.goal, entry.writer_hold), entry.text));
    each("reconnect_detail", (entry, name) => check(name, copy.reconnectDetail(entry.assignments), entry.text));
    check("regions", [copy.REGION_NEEDS_YOU, copy.REGION_TEAM, copy.REGION_WORK, copy.REGION_CONVERSATION], regions);
    check("conversation_labels", copy.conversationLabels, cases.conversation_labels);
    each("event_line", (entry, name) => check(name,
      copy.eventLine(entry.at_ms, entry.text_in, entry.utc_offset_minutes), entry.text));
    each("message_text", (entry, name) => check(name, copy.messageText(entry.message), entry.text));
    each("fold_toggle", (entry, name) => check(name, copy.foldToggle(entry.more, entry.open), entry.text));
    each("compose_address", (entry, name) => check(name, copy.composeAddress(entry.draft),
      entry.to === null ? null : { to: entry.to, text: entry.text }));
    each("bare_mention", (entry, name) => check(name, copy.bareMention(entry.draft), entry.text));
    check("start_in_progress", copy.START_IN_PROGRESS, cases.start_in_progress);
    check("goal_mark_column", copy.GOAL_MARK_COLUMN, cases.goal_mark_column);
    each("unknown_agent", (entry, name) => check(name, copy.unknownAgent(entry.name), entry.text));
    each("agent_picker_label", (entry, name) => check(name, copy.agentPickerLabel(entry.agent), entry.text));
    each("result_card", (entry, name) => check(name,
      [copy.resultCardLabel(entry.outcome, entry.name, entry.goal), copy.resultOwner(entry.outcome, entry.name)],
      [entry.label, entry.owner]));
    check("drawer_labels", copy.drawerLabels, cases.drawer_labels);
    each("task_pill", (entry, name) => {
      const pill = entry.stage ? copy.taskPill.forStage(entry.stage)
        : entry.outcome ? copy.taskPill.forOutcome(entry.outcome) : copy.taskPill.cancelled;
      check(name, pill, { label: entry.text, tone: entry.tone });
    });
    each("task_drawer_meta", (entry, name) => check(name, copy.taskDrawerMeta(entry.task, now), entry.text));
    each("offline_note", (entry, name) => check(name, copy.offlineNote(entry.name), entry.text));
    each("goal_pill", (entry, name) => check(name, copy.goalPill(entry.plan), entry.text));
    each("mark_label", (entry, name) => check(name, copy.markLabel(entry.mark), entry.text));
    each("remove_agent", (entry, name) => check(name, copy.removeAgent(entry.name), entry.text));
    each("remove_question", (entry, name) => check(name, copy.removeQuestion(entry.name), entry.text));
    each("tail_failed", (entry, name) => check(name, copy.tailFailed(entry.error), entry.text));
    each("tail_offline", (entry, name) => check(name, copy.tailOffline(entry.name), entry.text));
    each("drawer_task_line", (entry, name) => check(name, copy.drawerTaskLine(entry.pill, entry.goal), entry.text));
    each("thread_empty", (entry, name) => check(name, copy.threadEmpty(entry.name), entry.text));
    each("thread_placeholder", (entry, name) => check(name, copy.threadPlaceholder(entry.name), entry.text));
    each("agent_drawer_identity", (entry, name) => check(name, copy.agentDrawerIdentity(entry.participant, now), entry.text));
    each("terminal_tail", (entry, name) => check(name, copy.terminalTail(entry.rows), entry.tail));
    each("policy_chip", (entry, name) => check(name, copy.policyChip(entry.mode), entry.text));
    each("policy_description", (entry, name) => check(name, copy.policyDescription(entry.mode), entry.text));
    check("first_run", {
      title: copy.FIRST_RUN_TITLE, body: copy.FIRST_RUN_BODY,
      steps: copy.FIRST_RUN_STEPS.map((_, index) => copy.firstRunStep(index + 1)), start: copy.FIRST_RUN_STEPS[0][0],
      already: copy.FIRST_RUN_ALREADY, add_terminal: copy.ADD_AN_OPEN_TERMINAL,
    }, cases.first_run);
    // `clock` reads the browser's offset now when none is given, whatever the season of `at`.
    const at = 1765053060000;
    check("clock offset", copy.clock(at), copy.clock(at, -new Date().getTimezoneOffset()));
    return failures;
  }, { cases: copyFixture, regions: mission.regions });
  assert.deepEqual(failures, []);
});

test("Agent Board shows team, work and conversation side by side at 1440 and 2560", async (t) => {
  const { page, board, calls } = await openMissionBoard(t, mission.viewport.wide);
  assert.equal(await board.locator('[role="tab"], [role="tablist"]').count(), 0);
  // The team and the conversation load with the board, without a refresh.
  await page.waitForFunction((loading) => document.querySelector("#board-conversation-status")?.textContent !== loading,
    copyFixture.conversation_labels.loading);
  for (const action of ["agent.board", "agent.list", "agent.timeline"]) {
    assert(calls.some(({ request }) => request.action === action), "opening the board reads " + action);
  }
  for (const viewport of [mission.viewport.wide, mission.viewport.large]) {
    await page.setViewportSize(viewport);
    const frame = await board.boundingBox();
    assert(frame.width >= 1100, "a " + viewport.width + " px window shows a Wide board: " + frame.width);
    const boxes = await regionBoxes(board);
    const { Team: team, Work: work, Conversation: conversation, "Needs you": needs } = boxes;
    const expected = wideColumns(frame.width);
    assert.equal(Math.round(team.width), expected.team);
    assert.equal(Math.round(conversation.width), expected.conversation);
    assert(Math.abs(team.x - frame.x - 24) <= 1, "24 px margin before Team");
    assert(Math.abs(frame.x + frame.width - conversation.x - conversation.width - 24) <= 1, "24 px margin after Conversation");
    assert(Math.abs(work.x - team.x - team.width - 16) <= 1);
    assert(Math.abs(conversation.x - work.x - work.width - 16) <= 1);
    assert.equal(needs.x, work.x);
    assert(needs.y + needs.height <= work.y);
    assert.equal(team.y, needs.y);
    assert.equal(conversation.y, needs.y);
    // The browser's workspace rail leaves the board a little narrower than the native one.
    assert(work.width >= 420, "Work keeps room for its cards: " + work.width);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  }
});

test("Agent Board stacks the conversation under the work at medium width and everything at phone width", async (t) => {
  const { page, board } = await openMissionBoard(t, { width: 1300, height: 900 });
  const frame = await board.boundingBox();
  assert(frame.width >= 860 && frame.width < 1100, "a Medium board: " + frame.width);
  let boxes = await regionBoxes(board);
  assert.equal(Math.round(boxes.Team.width), 260);
  assert.equal(boxes.Conversation.x, boxes.Work.x);
  assert(boxes.Conversation.y >= boxes.Work.y + boxes.Work.height);
  assert(Math.abs(boxes.Work.x - boxes.Team.x - boxes.Team.width - 16) <= 1);
  assert(Math.abs(frame.x + frame.width - boxes.Work.x - boxes.Work.width - 24) <= 1);

  await page.setViewportSize(mission.viewport.compact);
  boxes = await regionBoxes(board);
  const order = mission.regions.map((name) => boxes[name]);
  for (const [index, box] of order.entries()) {
    assert.equal(box.x, order[0].x, mission.regions[index] + " shares the one column");
    assert.equal(box.width, order[0].width);
    if (index) assert(box.y >= order[index - 1].y + order[index - 1].height, mission.regions[index] + " follows");
  }
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test("Agent Board goal line opens the goal drawer and Escape returns focus to it", async (t) => {
  const { page, board } = await openMissionBoard(t, mission.viewport.wide);
  const goalLine = board.getByRole("button", { name: mission.goalLineEmpty, exact: true });
  await goalLine.click();
  const drawer = board.getByRole("dialog", { name: "Details", exact: true });
  await drawer.waitFor();
  await drawer.getByText("No goals yet.", { exact: true }).waitFor();
  const [frame, box, work] = await Promise.all([board.boundingBox(), drawer.boundingBox(),
    board.getByRole("region", { name: "Work", exact: true }).boundingBox()]);
  assert(Math.abs(box.width - (frame.width - 48) * .58) <= 1, "the drawer covers 58% of the board");
  assert(box.x < work.x + work.width && box.x > work.x, "the drawer slides over Work");
  // What the drawer covers leaves the tab order: Shift+Tab from Close stays out from under it.
  const covered = "#board-needs, #board-flow";
  assert.deepEqual(await page.evaluate((selector) => [...document.querySelectorAll(selector)].map((node) => node.inert),
    covered), [true, true]);
  await drawer.getByRole("button", { name: "Close", exact: true }).focus();
  await page.keyboard.press("Shift+Tab");
  assert(await page.evaluate((selector) => document.activeElement !== document.body &&
    !document.activeElement.closest(selector), covered), "Shift+Tab from Close lands outside the covered regions");
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await goalLine.evaluate((node) => node === document.activeElement));
  assert(await board.isVisible(), "Escape closes the drawer before it leaves the board");
  assert.deepEqual(await page.evaluate((selector) => [...document.querySelectorAll(selector)].map((node) => node.inert),
    covered), [false, false]);
});

test("Agent Board background refreshes leave the conversation's status text alone", async (t) => {
  const { page, board, calls, state } = await openMissionBoard(t, mission.viewport.wide);
  const [lead, worker] = mission.seed.participants;
  state.board.recent = [{ sequence: 1, kind: "message", from: worker, to: lead, text: "Status check" }];
  await clickRefresh(board);
  const status = board.locator("#board-conversation-status");
  await board.getByRole("log").getByText("Status check", { exact: true }).waitFor();
  const loading = copyFixture.conversation_labels.loading;
  await page.waitForFunction((loading) =>
    document.getElementById("board-conversation-status").textContent !== loading, loading);
  const settled = await status.textContent();
  // Record every text the status shows while background refreshes run.
  await page.evaluate(() => {
    window.statusTexts = [];
    const node = document.getElementById("board-conversation-status");
    new MutationObserver(() => window.statusTexts.push(node.textContent))
      .observe(node, { childList: true, characterData: true, subtree: true });
  });
  const reads = () => calls.filter(({ request }) => request.action === "agent.timeline").length;
  const timelineReads = reads();
  for (let round = 0; round < 2; round++) {
    const before = reads();
    await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
    await poll(() => reads() > before);
    await page.waitForFunction(() => !boardView.timelineRead);
  }
  assert(reads() > timelineReads, "the refreshes read the timeline");
  assert.deepEqual(await page.evaluate((loading) => window.statusTexts.filter((text) => text === loading), loading), []);
  assert.equal(await status.textContent(), settled);
});

test("Agent Board Needs you shows exactly three decisions and keeps that size across widths", async (t) => {
  const { page, board, state } = await openMissionBoard(t, mission.viewport.wide);
  const [lead, worker] = mission.seed.participants;
  state.board.proposals = Array.from({ length: 5 }, (_, index) => ({
    id: "40400000-0000-4000-8000-00000000001" + index, from: lead, to: worker,
    goal: "Decision " + (index + 1) + " " + "with a longer goal ".repeat(index % 2 ? 6 : 1),
    done_when: "Every region shows", artifacts: [], claimed: false,
  }));
  await clickRefresh(board);
  const list = board.locator("#board-attention-list");
  // The band shows three rows, then Show all; shown in full it keeps the three rows' height.
  await board.getByRole("button", { name: "Show all 5", exact: true }).click();
  await list.locator("article").nth(4).waitFor({ state: "attached" });
  const visibleRows = () => list.evaluate((node) => {
    const rows = [...node.children];
    const top = rows[0].getBoundingClientRect().top;
    // The band is as tall as the first three rows, so the fourth starts at its bottom edge.
    return { height: Math.round(node.clientHeight), three: Math.round(rows[2].getBoundingClientRect().bottom - top),
      scrolls: node.scrollHeight > node.clientHeight };
  });
  for (const viewport of [mission.viewport.wide, { width: 1300, height: 900 }, mission.viewport.compact, mission.viewport.large]) {
    await page.setViewportSize(viewport);
    await page.waitForFunction(() => {
      const node = document.getElementById("board-attention-list");
      const rows = [...node.children];
      return Math.abs(node.clientHeight - (rows[2].getBoundingClientRect().bottom - rows[0].getBoundingClientRect().top)) <= 1;
    }, undefined, { timeout: 2000 }).catch(() => {});
    const rows = await visibleRows();
    assert(Math.abs(rows.height - rows.three) <= 1, "three rows at " + viewport.width + ": " + JSON.stringify(rows));
    assert(rows.scrolls, "the rest scroll at " + viewport.width);
  }
});

test("Agent Board regions are named landmarks in keyboard order", async (t) => {
  const { page, board } = await openMissionBoard(t, mission.viewport.wide);
  // The first-run panel stands in for these regions only on an empty board.
  const names = await page.evaluate(() => [...document.querySelectorAll(
    "#board-content > section:not(#board-first-run), #board-flow > section")]
    .map((node) => node.getAttribute("aria-label") ??
      document.getElementById(node.getAttribute("aria-labelledby"))?.textContent));
  assert.deepEqual(names, mission.regions);
  // Tab order follows the document: the header's goal line, then each region in turn.
  assert.equal(await board.locator('[tabindex]:not([tabindex="-1"]):not([tabindex="0"])').count(), 0);
  const nodes = [await board.getByRole("button", { name: mission.goalLineEmpty, exact: true }).elementHandle()];
  for (const name of mission.regions) {
    nodes.push(await board.getByRole("region", { name, exact: true }).elementHandle());
  }
  const following = await page.evaluate((list) => list.slice(1).map((node, index) =>
    Boolean(list[index].compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING)), nodes);
  assert.deepEqual(following, mission.regions.map(() => true));
  await board.getByRole("button", { name: mission.goalLineEmpty, exact: true }).focus();
  await page.keyboard.press("Tab");
  assert(await page.evaluate(() => Boolean(document.activeElement.closest(".board-header"))),
    "the policy chip and header actions follow the goal line");
});

// A workspace whose panes are all Agent terminals, so the fixture daemon reports each
// participant bound to one as online. Participants on other panes read as offline.
const agentPanes = [fixture.pane, secondPane, ...[1, 2, 3, 4].map((n) => "60600000-0000-4000-8000-00000000000" + n)];
const offlinePane = "60600000-0000-4000-8000-0000000000ff";
const agentWorkspace = {
  ...userWorkspace,
  panes: agentPanes.map((id) => ({ ...userWorkspace.panes[0], id, role: "agent" })),
};
const NOW = copyFixture.now_ms;
const minutesAgo = (minutes) => NOW - minutes * 60_000;
const agent = (name, index, values = {}) => ({
  name, pane: index === null ? offlinePane : agentPanes[index], online: index !== null, nudges: true, ...values,
});
const standalone = (n, goal, to, values = {}) => ({
  id: "60700000-0000-4000-8000-00000000000" + n, from: "lead", to, goal, done_when: "Done", artifacts: [],
  claimed: false, ...values,
});

async function openTeamBoard(t, configure) {
  const started = await start(t, agentWorkspace);
  const { page, state } = started;
  await page.clock.setFixedTime(NOW);
  state.board.orchestrator = "lead";
  configure(state);
  await page.setViewportSize(mission.viewport.wide);
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  const board = page.getByRole("region", { name: "Agent Board", exact: true });
  const team = board.getByRole("region", { name: "Team", exact: true });
  const work = board.getByRole("region", { name: "Work", exact: true });
  const needs = board.getByRole("region", { name: "Needs you", exact: true });
  await team.locator("[data-agent-card]").first().waitFor();
  return { ...started, board, team, work, needs };
}
const cardTexts = (card) => card.locator("[data-card-text]").allTextContents();
const rowTitles = (needs) => needs.locator("#board-attention-list article h3").allTextContents();

test("Agent Board cards show client, model, role, state and last line", async (t) => {
  const { team } = await openTeamBoard(t, (state) => {
    state.board.participants = [
      agent("builder-1", 1, { client: "claude", model: "sonnet", role: "Builder", agent_state: "thinking",
        last_line: "cargo test pointer", last_output_at: minutesAgo(1) }),
      agent("builder-2", 2, { client: "codex", model: null, role: "Builder", agent_state: "waiting_for_approval", nudges: false }),
      agent("reviewer", null, { client: "agy", last_line: "hidden while offline" }),
      agent("lead", 0, { client: "claude", model: "Opus 5.5" }),
    ];
    state.board.tasks = [standalone(1, "Fix selection on resize", "builder-1", { claimed: true, claimed_at_ms: minutesAgo(14) })];
  });
  const cards = team.locator("[data-agent-card]");
  // The orchestrator comes first, whatever the board order.
  assert.deepEqual(await cards.evaluateAll((nodes) => nodes.map((node) => node.dataset.focusGroup)),
    ["lead", "builder-1", "builder-2", "reviewer"]);
  assert.deepEqual(await team.getByRole("button", { name: /^Show tasks for / }).evaluateAll((nodes) =>
    nodes.map((node) => node.getAttribute("aria-label"))),
  ["Show tasks for lead", "Show tasks for builder-1", "Show tasks for builder-2", "Show tasks for reviewer"]);
  const card = (name) => team.locator(`[data-agent-card][data-focus-group="${name}"]`);
  assert.equal(await card("builder-1").getAttribute("aria-label"), "builder-1, Thinking, Claude · sonnet");
  assert.equal(await team.getByRole("group", { name: "builder-1, Thinking, Claude · sonnet", exact: true }).count(), 1);

  const lead = await cardTexts(card("lead"));
  assert.deepEqual(lead.slice(0, 4), ["C", "lead", "Idle", "Claude · Opus 5.5"]);
  assert(lead.includes("Lead"));
  const builder = await cardTexts(card("builder-1"));
  assert.deepEqual(builder.slice(0, 5),
    ["C", "builder-1", "Thinking", "Claude · sonnet", "Builder · Fix selection on resize · 14m"]);
  assert(builder.includes("› cargo test pointer"));
  assert(builder.includes("active 1m ago"));
  const waiting = await cardTexts(card("builder-2"));
  assert.deepEqual(waiting.slice(0, 5), ["X", "builder-2", "Needs approval", "Nudges off", "Codex · default model"]);
  const reviewer = await cardTexts(card("reviewer"));
  assert.deepEqual(reviewer.slice(0, 4), ["A", "reviewer", "Offline", "Agy · model unknown"]);
  assert(!reviewer.some((text) => text.startsWith("›")));

  // The client mark is named for the client, in its fixed colour.
  const marks = await team.locator("[data-client-mark]").evaluateAll((nodes) =>
    nodes.map((node) => [node.textContent, node.getAttribute("aria-label"), getComputedStyle(node).backgroundColor]));
  assert.deepEqual(marks, [
    ["C", "Claude", "rgb(217, 119, 87)"], ["C", "Claude", "rgb(217, 119, 87)"],
    ["X", "Codex", "rgb(154, 164, 255)"], ["A", "Agy", "rgb(79, 163, 247)"],
  ]);
  const tone = (name) => card(name).locator("[data-state-pill]").getAttribute("data-tone");
  assert.deepEqual([await tone("builder-1"), await tone("builder-2"), await tone("reviewer")], ["working", "waiting", "muted"]);

  // The card's first button comes from the shared scenario.
  const { primaryOnline, primaryOffline } = require("../fixtures/workbench-ux-scenarios.json")
    .board_participants_and_inbox.expected;
  assert.equal(await card("builder-1").getByRole("button", { name: primaryOnline + " · builder-1", exact: true }).count(), 1);
  assert.equal(await card("reviewer").getByRole("button", { name: primaryOffline + " · reviewer", exact: true }).count(), 1);
  // The card's actions share one row; removing an agent lives in its drawer.
  const routine = await card("builder-1").locator(".board-card-actions > button").evaluateAll((nodes) =>
    nodes.map((node) => node.getBoundingClientRect().y));
  assert(routine.length >= 2 && routine.every((y) => y === routine[0]), "routine actions on one row: " + JSON.stringify(routine));
  assert.equal(await card("builder-1").getByRole("button", { name: /Remove/ }).count(), 0);
  const cardBox = await card("builder-1").boundingBox();
  // Every action fits inside its card in the 260 px Team column beside the sidebar.
  for (const name of ["lead", "builder-1", "reviewer"]) {
    const box = await card(name).boundingBox();
    const rights = await card(name).locator(".controls button").evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().right));
    assert(rights.every((right) => right <= box.x + box.width), name + ": " + JSON.stringify([rights, box]));
  }
  // The card surface carries no button chevron.
  assert.equal(await card("lead").locator(".board-card-body").evaluate((node) => getComputedStyle(node, "::before").content),
    "none");
  assert(routine.length === 2 && cardBox.width > 0);
});

test("Agent Board card click filters the work and Show all clears it", async (t) => {
  const { board, team, work } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1), agent("reviewer", 2)];
    state.board.tasks = [
      standalone(1, "Collect evidence", "builder", { created_at_ms: minutesAgo(5) }),
      standalone(2, "Check the notes", "reviewer", { created_at_ms: minutesAgo(3) }),
    ];
  });
  const body = team.getByRole("button", { name: "Show tasks for builder", exact: true });
  await work.getByText("Check the notes", { exact: true }).waitFor();
  await body.click();
  await work.getByText("Showing tasks for builder", { exact: true }).waitFor();
  assert.equal(await body.getAttribute("aria-pressed"), "true");
  assert.equal(await work.getByText("Check the notes", { exact: true }).count(), 0);
  await work.getByText("Collect evidence", { exact: true }).waitFor();
  await work.getByRole("button", { name: "Show all", exact: true }).click();
  await work.getByText("Check the notes", { exact: true }).waitFor();
  assert.equal(await work.getByText("Showing tasks for builder", { exact: true }).count(), 0);
  assert.equal(await body.getAttribute("aria-pressed"), "false");
  assert(await board.evaluate(() => document.activeElement.getAttribute("aria-label") === "Show tasks for builder"));

  // Clicking the card again clears the filter too.
  await body.click();
  await work.getByText("Showing tasks for builder", { exact: true }).waitFor();
  await body.click();
  await work.getByText("Check the notes", { exact: true }).waitFor();
  assert.equal(await body.getAttribute("aria-pressed"), "false");
});

function everyKindOfDecision(state) {
  state.board.participants = [
    agent("lead", 0), agent("reviewer", 1),
    agent("builder-2", 2, { agent_state: "waiting_for_approval", last_line: "Allow this command? (y/n)" }),
    agent("blocked-one", 3), agent("away", null), agent("docs", 4),
  ];
  state.board.proposals = [standalone(1, "Review release notes", "reviewer", { created_at_ms: minutesAgo(2) })];
  state.board.tasks = [standalone(2, "Collect evidence", "away", { created_at_ms: minutesAgo(9) })];
  state.board.recent = [
    { sequence: 1, at_ms: minutesAgo(4), kind: "message", from: "docs", to: "the person", text: "Ship it tonight?" },
    { sequence: 2, at_ms: minutesAgo(31), kind: "task_finished", name: "blocked-one",
      task: "60700000-0000-4000-8000-000000000009", outcome: "blocked", result: "Waiting for the API key" },
  ];
  state.plans.lead = "lead";
  state.plans.active = {
    id: "60800000-0000-4000-8000-000000000001", lead: "lead", team: ["reviewer"], goal: "Prepare release",
    status: "awaiting_approval", revision: 2, approval: null, feedback: null, cancellation_reason: null,
    tasks: [{
      spec: { id: "build", assignee: "reviewer", goal: "Build release", access: "read", done_when: "Built",
        dependencies: [], expected_outputs: [] },
      status: "ready", attempts: [], recoveries: [],
    }],
  };
}

test("Agent Board Needs you orders requests, revisions, proposals, waiting, blocked and asks", async (t) => {
  // Agent requests take the first place in Task 14; every other kind is here.
  const { needs } = await openTeamBoard(t, everyKindOfDecision);
  await needs.getByRole("button", { name: "Show all 6", exact: true }).click();
  await needs.locator("#board-attention-list article").nth(5).waitFor();
  assert.deepEqual(await rowTitles(needs), [
    "Plan revision 2 · 1 task from lead",
    "Review release notes",
    "builder-2 is waiting for approval in its terminal",
    "blocked-one is blocked",
    "away",
    "docs asks",
  ]);
  await needs.getByText("Needs you · 6", { exact: true }).waitFor();
  const text = await needs.innerText();
  for (const expected of [
    "From lead → reviewer · proposed 2m ago", "Allow this command? (y/n)", "31m · Waiting for the API key",
    "Ship it tonight? · 4m ago", "Offline · 1 active assignment",
  ]) assert(text.includes(expected), expected + " in Needs you");
  const buttons = await needs.locator("#board-attention-list button").allTextContents();
  for (const expected of [
    "Review", "Approve revision 2", "Review task", "Approve task", "Open terminal", "Follow-up task",
    // The reconnect row keeps its copy; the offline card says Reconnect.
    "Reconnect participant", "Dismiss", "Reply",
  ]) assert(buttons.includes(expected), expected + " in " + buttons);
  // Each row keeps its decisions on the row.
  const row = needs.locator("#board-attention-list article").first();
  const [title, approve] = await Promise.all([row.locator("h3").boundingBox(),
    row.getByRole("button", { name: "Approve revision 2", exact: true }).boundingBox()]);
  assert(approve.y < title.y + title.height + 40);
});

test("Agent Board Needs you shows three rows, then Show all, and says when nothing needs you", async (t) => {
  const { board, needs, state } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0)];
    state.board.proposals = [1, 2, 3, 4, 5].map((n) =>
      standalone(n, "Proposal " + n, "lead", { created_at_ms: minutesAgo(n) }));
  });
  const rows = needs.locator("#board-attention-list article");
  await rows.nth(2).waitFor();
  assert.equal(await rows.count(), 3);
  await needs.getByText("Needs you · 5", { exact: true }).waitFor();
  const showAll = needs.getByRole("button", { name: "Show all 5", exact: true });
  await showAll.click();
  await rows.nth(4).waitFor();
  assert.equal(await showAll.count(), 0);
  // Focus lands on the first row Show all revealed.
  assert.equal(await board.evaluate(() => document.activeElement.closest("article")?.querySelector("h3")?.textContent),
    "Proposal 4");

  state.board.proposals = [];
  await clickRefresh(board);
  await needs.getByText(copyFixture.nothing_needs_you, { exact: true }).waitFor();
  assert.equal(await rows.count(), 0);
  assert.equal(await needs.locator("#board-attention-heading").textContent(), "Needs you");
});

test("Agent Board work columns split standalone and goal tasks by stage with ages", async (t) => {
  const columns = require("../fixtures/workbench-ux-scenarios.json").board_decision_queue.expected.workColumns;
  const { work } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1, { last_line: "cargo build" })];
    state.board.tasks = [
      standalone(1, "Collect evidence", "builder", { created_at_ms: minutesAgo(5) }),
      standalone(2, "Write the patch", "builder", { claimed: true, created_at_ms: minutesAgo(20), claimed_at_ms: minutesAgo(14) }),
    ];
    const task = (id, assignee, goal, status, values = {}) => ({
      spec: { id, assignee, goal, access: "read", done_when: "done", dependencies: [], expected_outputs: [] },
      status, attempts: [], recoveries: [], ...values,
    });
    const review = task("review", "reviewer", "Review the patch", "running", {
      attempts: [{ id: "60800000-0000-4000-8000-000000000003", assignee: "reviewer", pane: offlinePane,
        outcome: null, result: null, started_at_ms: minutesAgo(2) }],
    });
    const notes = task("notes", "builder", "Write release notes", "waiting_on_prerequisites");
    const patch = task("patch", "builder", "Prepare patch", "done");
    notes.spec.dependencies = ["patch", "review"];
    const publish = task("publish", "lead", "Publish release", "waiting_on_prerequisites");
    publish.spec.dependencies = ["review", "patch"];
    state.plans.lead = "lead";
    state.plans.active = {
      id: "60800000-0000-4000-8000-000000000002", lead: "lead", team: ["builder", "reviewer"], goal: "Ship it",
      status: "running", revision: 1, approval: null, feedback: null, cancellation_reason: null,
      tasks: [patch, review, notes, publish, task("tag", "lead", "Tag the release", "waiting_for_writer")],
    };
  });
  await work.getByText("Review the patch", { exact: true }).waitFor();
  const headings = work.locator("[data-work-column] h4");
  assert.deepEqual(await headings.allTextContents(), [columns[0] + " · 4", columns[1] + " · 2", columns[2] + " · 0"]);
  // Side by side at a desktop width, sharing the work equally.
  const boxes = await headings.evaluateAll((nodes) => nodes.map((node) => node.parentElement.getBoundingClientRect())
    .map(({ x, y, width }) => ({ x, y, width })));
  assert(boxes.every(({ y }) => y === boxes[0].y), JSON.stringify(boxes));
  assert(boxes[0].x < boxes[1].x && boxes[1].x < boxes[2].x);
  assert(Math.abs(boxes[0].width - boxes[2].width) < 1);
  const column = (text) => work.getByText(text, { exact: true }).first()
    .evaluate((node) => node.closest("[data-work-column]").dataset.workColumn);
  for (const text of ["Collect evidence", "builder · 5m", "Write release notes", "Publish release", "Tag the release", "waits for a writer"]) {
    assert.equal(await column(text), "queued", text);
  }
  assert.deepEqual(await work.locator(".board-work-note").allTextContents(),
    ["after task 2", "after task 2", "waits for a writer"]);
  for (const text of ["Write the patch", "builder · 14m", "› cargo build", "Review the patch", "reviewer · 2m"]) {
    assert.equal(await column(text), "in_progress", text);
  }
  assert.equal(await work.locator("[data-work-column] [data-pill]").filter({ hasText: /^Goal$/ }).count(), 4);
  await work.getByText(copyFixture.column_empty.find(({ column }) => column === "done").text, { exact: true }).waitFor();
  // A title wraps to a second line in a narrow column instead of being cut short.
  const title = work.getByRole("button", { name: "Write release notes", exact: true });
  assert(await title.evaluate((node) => {
    const text = node.querySelector(".board-work-title-text");
    const range = document.createRange();
    range.selectNodeContents(text.firstChild);
    return new Set([...range.getClientRects()].map(({ top }) => Math.round(top))).size === 2 &&
      text.scrollHeight <= text.clientHeight + 1 && getComputedStyle(node, "::before").content === "none";
  }), "the title reads in full on two lines");
  // Below 400 px of Work the columns stack, each the full width of the work.
  const page = work.page();
  await page.setViewportSize(mission.viewport.compact);
  await page.waitForFunction(() => {
    const [first, second] = document.querySelectorAll("[data-work-column]");
    return second.getBoundingClientRect().top >= first.getBoundingClientRect().bottom;
  });
  const stacked = await headings.evaluateAll((nodes) => nodes.map((node) => node.parentElement.getBoundingClientRect())
    .map(({ x, y, width }) => ({ x, y, width })));
  assert(stacked.every(({ x, width }) => x === stacked[0].x && width === stacked[0].width), JSON.stringify(stacked));
  assert(stacked[0].y < stacked[1].y && stacked[1].y < stacked[2].y);
  await page.setViewportSize(mission.viewport.wide);
  // Each standalone card opens the task drawer.
  await work.getByRole("button", { name: "Collect evidence", exact: true }).click();
  await page.locator("#board-drawer-title").getByText("Collect evidence", { exact: true }).waitFor();
});

test("Agent Board Done shows results with outcomes, opens them and links to the conversation", async (t) => {
  const { board, work, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    const dispatched = (sequence, id, goal) => ({ sequence, at_ms: minutesAgo(30), kind: "task_dispatched",
      task: standalone(id, goal, "builder") });
    state.board.recent = [
      dispatched(1, 1, "Collect evidence"),
      dispatched(2, 2, "Write the patch"),
      { sequence: 3, at_ms: minutesAgo(12), kind: "task_finished", name: "builder",
        task: standalone(1, "", "").id, outcome: "completed", result: "Evidence collected" },
      { sequence: 4, at_ms: minutesAgo(3), kind: "task_finished", name: "builder",
        task: standalone(2, "", "").id, outcome: "blocked", result: "Waiting for review" },
      { sequence: 5, at_ms: minutesAgo(1), kind: "plan_task_reported", plan: "60800000-0000-4000-8000-0000000000aa",
        task_id: "gone", assignee: "lead", lead: "lead", outcome: "completed" },
    ];
  });
  const done = work.locator('[data-work-column="done"]');
  await done.getByText("Collect evidence", { exact: true }).waitFor();
  assert.equal(await done.locator("h4").textContent(), "Done · 3");
  // Newest first, each with the agent, its age and the outcome.
  assert.deepEqual(await done.locator(".board-work-card .board-work-title").allTextContents(),
    ["gone", "Write the patch", "Collect evidence"]);
  const card = (key) => done.locator(`[data-focus-group="${key}"]`);
  assert.deepEqual(await card("result-4").locator(".board-meta, [data-state-pill]").allTextContents(),
    ["builder · 3m ago", "Blocked"]);
  assert.equal(await card("result-4").locator("[data-state-pill]").getAttribute("data-tone"), "bad");
  assert.equal(await card("result-3").locator("[data-state-pill]").textContent(), "Completed");
  // A report from a goal the board no longer holds is text, not a control.
  assert.equal(await card("report-5").getByRole("button").count(), 0);
  assert.deepEqual(await card("report-5").locator("[data-pill]").allTextContents(), ["Goal"]);
  // A result opens in the drawer; closing it returns focus to its card.
  const open = done.getByRole("button", { name: "Write the patch", exact: true });
  await open.click();
  const drawer = board.getByRole("region", { name: "Result details", exact: true });
  await drawer.getByText("Waiting for review", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await open.evaluate((node) => node === document.activeElement));
  // Show all in Conversation filters the conversation to results.
  await done.getByRole("button", { name: copyFixture.team_and_work_labels.show_all_in_conversation, exact: true }).click();
  const results = board.locator("#board-conversation-filters")
    .getByRole("button", { name: copyFixture.conversation_labels.filter_results, exact: true });
  assert.equal(await results.getAttribute("aria-pressed"), "true");
  assert(await results.evaluate((node) => node === document.activeElement));
  const feed = board.locator("#board-feed");
  assert.equal(await feed.locator("li").count(), 3);
  assert.match(await feed.innerText(), /Plan task Completed · lead · gone/);
});

test("Agent Board Results shows a goal report for the assignee and lead only", async (t) => {
  const { board, work } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1), agent("reviewer", 2)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(1), kind: "plan_task_reported", plan: "60800000-0000-4000-8000-0000000000aa",
        task_id: "patch", assignee: "builder", lead: "lead", outcome: "blocked" },
    ];
  });
  await work.getByRole("button", { name: copyFixture.team_and_work_labels.show_all_in_conversation, exact: true }).click();
  const feed = board.locator("#board-feed");
  const choose = async (name) => {
    await board.locator("#board-conversation-agent").click();
    await board.locator("#board-conversation-agents").getByRole("button", { name, exact: true }).click();
  };
  for (const name of ["builder", "lead"]) {
    await choose(name);
    assert.match(await feed.innerText(), /Plan task Blocked · builder · patch/);
    assert.equal(await feed.getByRole("button").count(), 0);
  }
  await choose("reviewer");
  assert.equal(await feed.locator("li").count(), 0);
});

test("Agent Board returns focus to the region, not a hidden result row, when its row is not shown", async (t) => {
  const { board, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(30), kind: "task_dispatched", task: standalone(1, "Collect evidence", "builder") },
      { sequence: 2, at_ms: minutesAgo(12), kind: "task_finished", name: "builder",
        task: standalone(1, "", "").id, outcome: "completed", result: "Evidence collected" },
    ];
  });
  const row = board.locator("#board-feed [data-result-sequence]").first();
  await row.waitFor();
  await row.evaluate((node) => node.click());
  const drawer = drawerOf(board);
  await drawer.waitFor();
  // The row leaves the layout while the drawer is open (the filter or the window dropped it).
  await page.evaluate(() => { for (const node of document.querySelectorAll("#board-feed [data-result-sequence]")) node.hidden = true; });
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  const focus = await page.evaluate(() => ({
    result: document.activeElement.hasAttribute("data-result-sequence"),
    shown: document.activeElement.getClientRects().length > 0, board: document.getElementById("agent-board").contains(document.activeElement),
  }));
  assert.deepEqual(focus, { result: false, shown: true, board: true });
});

test("Agent Board does not return focus to a drawer opener a goal drawer replaced", async (t) => {
  const { board, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  const details = board.locator('#board-agent-cards [data-focus-group="builder"] [data-focus-key="details"]');
  await details.click();
  const drawer = drawerOf(board);
  await drawer.waitFor();
  // Replace the agent drawer with the goal drawer, opened with no opener (as from Review).
  await board.locator("#board-goal-line").evaluate((node) => node.click());
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert.equal(await details.evaluate((node) => node === document.activeElement), false, "focus is not on the old opener");
});

test("Agent Board Reply and Show all beside an open drawer close it and keep the keyboard", async (t) => {
  const { board, team, work, needs, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("docs", 1), agent("builder", 2)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(30), kind: "task_dispatched", task: standalone(1, "Collect evidence", "builder") },
      { sequence: 2, at_ms: minutesAgo(12), kind: "task_finished", name: "builder",
        task: standalone(1, "", "").id, outcome: "completed", result: "Evidence collected" },
      { sequence: 3, at_ms: minutesAgo(4), kind: "message", from: "docs", to: "the person", text: "Ship it tonight?" },
    ];
  });
  await page.setViewportSize({ width: 1700, height: 900 });
  const drawer = drawerOf(board);
  const openDrawer = async () => {
    await team.locator('[data-agent-card][data-focus-group="builder"]')
      .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true }).click();
    await drawer.locator("#board-drawer-header").getByRole("heading", { name: "builder", exact: true }).waitFor();
  };
  // Needs you and Work sit beside the drawer; a control there runs as if clicked.
  const press = (control) => control.evaluate((node) => node.click());
  await openDrawer();
  const reply = needs.locator("#board-attention-list article").filter({
    has: page.getByRole("heading", { name: "docs asks", exact: true }) }).locator("button", { hasText: "Reply" });
  await press(reply);
  await drawer.waitFor({ state: "hidden" });
  const message = board.getByRole("textbox", { name: copyFixture.conversation_labels.compose_label, exact: true });
  assert(await message.evaluate((node) => node === document.activeElement), "the box takes focus");
  await page.keyboard.type("Yes, ship it.");
  assert.equal(await message.inputValue(), "@docs Yes, ship it.");

  await openDrawer();
  const showAll = work.locator('[data-work-column="done"]')
    .locator("button", { hasText: copyFixture.team_and_work_labels.show_all_in_conversation });
  await press(showAll);
  await drawer.waitFor({ state: "hidden" });
  const results = board.locator("#board-conversation-filters")
    .getByRole("button", { name: copyFixture.conversation_labels.filter_results, exact: true });
  assert.equal(await results.getAttribute("aria-pressed"), "true");
  assert(await results.evaluate((node) => node === document.activeElement), "the Results filter takes focus");
});

test("Agent Board hides the setup step while a drawer is open, as the native board does", async (t) => {
  const { board, team, needs, state } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", null)];
    state.board.proposals = [standalone(1, "Review release notes", "lead", { created_at_ms: minutesAgo(2) })];
  });
  const heading = needs.locator("#board-attention-heading");
  const setup = needs.locator('#board-attention-list > [data-attention-kind="setup"]');
  await setup.waitFor();
  assert.equal(await heading.textContent(), "Needs you · 2");
  await team.getByRole("button", { name: "Add an open terminal", exact: true }).click();
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await editor.waitFor();
  await setup.waitFor({ state: "detached" });
  assert.equal(await heading.textContent(), "Needs you · 1");
  assert.equal(await needs.locator("#board-attention-list > article").count(), 1);
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await setup.waitFor();
  assert.equal(await heading.textContent(), "Needs you · 2");
  assert.equal(state.board.proposals.length, 1);
});

test("Agent Board asks clear after a reply and Dismiss hides them in this browser", async (t) => {
  const { board, needs, page, state, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("docs", 1), agent("builder", 2)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(4), kind: "message", from: "docs", to: "the person", text: "Ship it tonight?" },
      { sequence: 2, at_ms: minutesAgo(2), kind: "message", from: "builder", to: "the person", text: "Merge now?" },
    ];
  });
  await needs.getByText("docs asks", { exact: true }).waitFor();
  await needs.getByText("builder asks", { exact: true }).waitFor();
  const row = (title) => needs.locator("#board-attention-list article").filter({
    has: page.getByRole("heading", { name: title, exact: true }) });
  await row("docs asks").getByRole("button", { name: "Reply", exact: true }).click();
  // Reply starts the conversation box with the agent's name and puts the cursor after it.
  const message = board.getByRole("textbox", { name: copyFixture.conversation_labels.compose_label, exact: true });
  assert.equal(await message.inputValue(), "@docs ");
  assert(await message.evaluate((node) => node === document.activeElement &&
    node.selectionStart === node.value.length));
  await page.keyboard.type("Yes, ship it.");
  await page.keyboard.press("Enter");
  await row("docs asks").waitFor({ state: "detached" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.send").map(({ request }) => request), [
    { action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "docs", text: "Yes, ship it." },
  ]);

  await row("builder asks").getByRole("button", { name: "Dismiss", exact: true }).click();
  await row("builder asks").waitFor({ state: "detached" });
  await needs.getByText(copyFixture.nothing_needs_you, { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => JSON.parse(localStorage.getItem("daedalus.board.dismissedAsks"))),
    { [fixture.workspace]: [2] });
  // A dismissed question stays hidden across board reads.
  await clickRefresh(board);
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  assert.equal(await row("builder asks").count(), 0);
  assert.equal(state.board.recent.length, 3);
});

test("Agent Board Dismiss moves focus to the next row, then the previous one, and keeps 200 per workspace", async (t) => {
  const { board, needs, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("docs", 1), agent("builder", 2), agent("reviewer", 3)];
    state.board.recent = ["docs", "builder", "reviewer"].map((from, index) => ({
      sequence: index + 1, at_ms: minutesAgo(5 - index), kind: "message", from, to: "the person", text: "Ready?" }));
  });
  const earlier = Array.from({ length: 200 }, (_, index) => 1000 + index);
  await page.evaluate(([workspace, list]) => localStorage.setItem("daedalus.board.dismissedAsks",
    JSON.stringify({ [workspace]: list, other: [7] })), [fixture.workspace, earlier]);
  const dismiss = (title) => needs.locator("#board-attention-list article").filter({
    has: page.getByRole("heading", { name: title, exact: true }) }).getByRole("button", { name: "Dismiss", exact: true });
  const focused = (control) => control.evaluate((node) => node === document.activeElement);
  await dismiss("reviewer asks").waitFor();
  // The next row takes focus.
  await dismiss("builder asks").click();
  assert(await focused(dismiss("reviewer asks")));
  // With no next row, the one before it does.
  await dismiss("reviewer asks").click();
  assert(await focused(dismiss("docs asks")));
  // With no row left, the board's region focus does.
  await dismiss("docs asks").click();
  await needs.getByText(copyFixture.nothing_needs_you, { exact: true }).waitFor();
  assert(await page.evaluate(() => {
    const goal = document.getElementById("board-goal-line");
    return document.activeElement === (goal.hidden ? document.getElementById("reload-board") : goal);
  }));
  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem("daedalus.board.dismissedAsks")));
  assert.equal(stored[fixture.workspace].length, 200);
  assert.deepEqual(stored[fixture.workspace].slice(-3), [2, 3, 1]);
  assert.equal(stored[fixture.workspace][0], 1003);
  assert.deepEqual(stored.other, [7]);
  await clickRefresh(board);
  await board.getByText("Board refreshed.", { exact: true }).waitFor();
  assert.equal(await needs.locator("#board-attention-list article").count(), 0);
});

test("Agent Board adds an open terminal to the board with its brief", async (t) => {
  const { board, team, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0)];
  });
  await team.getByRole("button", { name: "Add an open terminal", exact: true }).click();
  const editor = board.getByRole("region", { name: "Add an open terminal", exact: true });
  await editor.getByLabel("Agent terminal", { exact: true }).selectOption(secondPane);
  await editor.getByLabel("Name", { exact: true }).fill("reviewer");
  await editor.getByRole("button", { name: "Add to board", exact: true }).click();
  await board.getByText("reviewer registered.", { exact: true }).waitFor();
  const [join] = calls.filter(({ request }) => request.action === "agent.join").map(({ request }) => request);
  assert.deepEqual(join, { action: "agent.join", workspace_id: fixture.workspace, name: "reviewer", pane: secondPane, deliver_brief: true });
  await team.locator('[data-agent-card][data-focus-group="reviewer"]').waitFor();
});

// The conversation: one feed of messages, results and the board's other events, newest at the
// bottom, with the box the person writes in under it. The browser mirror of the native
// `controller_tests::agent_board::conversation`.
const labels = copyFixture.conversation_labels;
const sends = (calls) => calls.filter(({ request }) => request.action === "agent.send").map(({ request }) => request);
// The text a copy function gives in this page, for times that read in the browser's zone.
const pageCopy = (page, name, ...args) => page.evaluate(async ([name, args]) =>
  (await import("/workbench-agent-board-copy.js"))[name](...args), [name, args]);

async function openConversation(t, configure) {
  const opened = await openTeamBoard(t, configure);
  const conversation = opened.board.getByRole("region", { name: "Conversation", exact: true });
  const feed = conversation.getByRole("log");
  const compose = conversation.getByRole("textbox", { name: labels.compose_label, exact: true });
  return { ...opened, conversation, feed, compose };
}

test("Agent Board conversation reads messages as chat with times and parties", async (t) => {
  const many = Array.from({ length: 40 }, (_, index) => ({ sequence: index + 10, at_ms: minutesAgo(30 - index / 2),
    kind: "message", from: "lead", to: "builder", text: "Earlier note " + (index + 1) }));
  const { page, feed, conversation, state, board } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.recent = [
      ...many,
      { sequence: 60, at_ms: minutesAgo(6), kind: "message", from: "lead", to: "builder", text: "Run the suite\nthen report" },
      { sequence: 61, at_ms: minutesAgo(5), kind: "message", from: "the person", to: "the team", text: "Ship tonight" },
      { sequence: 62, at_ms: minutesAgo(4), kind: "message", from: "builder", to: "the person", text: "Merge now?" },
    ];
  });
  // The timeline loads with the board, newest at the bottom.
  const newest = feed.getByText("Merge now?", { exact: true });
  await newest.waitFor();
  const messages = feed.locator(".board-message");
  const last = async (count) => (await messages.evaluateAll((items) => items.map((item) => [
    item.querySelector(".board-message-meta").textContent, item.querySelector(".board-message-body").textContent,
  ]))).slice(-count);
  assert.deepEqual(await last(3), [
    [await pageCopy(page, "messageHeader", minutesAgo(6), "lead", "builder"), "Run the suite\nthen report"],
    [await pageCopy(page, "messageHeader", minutesAgo(5), "the person", "the team"), "Ship tonight"],
    [await pageCopy(page, "messageHeader", minutesAgo(4), "builder", "the person"), "Merge now?"],
  ]);
  // The person reads as "you" and the whole team as "team".
  assert.match((await last(3))[1][0], /^\d\d:\d\d · you → team$/);
  assert.match((await last(3))[2][0], /^\d\d:\d\d · builder → you$/);
  // The feed follows its newest entry, and the filters stay pinned above it while it scrolls.
  const region = conversation;
  const filters = board.locator("#board-conversation-filters");
  const inView = async (locator) => {
    const [box, frame] = [await locator.boundingBox(), await region.boundingBox()];
    return box.y >= frame.y - 1 && box.y + box.height <= frame.y + frame.height + 1;
  };
  await page.waitForFunction(() => {
    const region = document.getElementById("board-conversation");
    return region.scrollHeight - region.clientHeight - region.scrollTop < 2;
  });
  assert(await inView(newest), "the newest message is in view");
  assert(await inView(filters) && await inView(board.locator("#board-compose")));
  await region.evaluate((node) => { node.scrollTop = node.scrollHeight / 2; });
  assert(await inView(filters), "the filters stay above the feed");
  assert(await inView(board.locator("#board-compose")), "the box stays under the feed");
  // A new message keeps the newest entry in view.
  await region.evaluate((node) => { node.scrollTop = node.scrollHeight; });
  state.board.recent.push({ sequence: 63, at_ms: minutesAgo(1), kind: "message", from: "lead", to: "the person", text: "Done" });
  await clickRefresh(board);
  await feed.getByText("Done", { exact: true }).waitFor();
  await page.waitForFunction(() => {
    const region = document.getElementById("board-conversation");
    return region.scrollHeight - region.clientHeight - region.scrollTop < 2;
  });
  assert.equal(await feed.getAttribute("aria-labelledby"), "board-conversation-heading");
});

test("Agent Board message text with bidi overrides and zero-width characters renders inert", async (t) => {
  // With the right-to-left override left in, "Pay to gnp.exe" would read as "Pay to exe.png".
  const spoof = "Pay to \u202Egnp.exe\u202C now\u200B";
  const { board, team, feed } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.recent = [{ sequence: 1, at_ms: minutesAgo(3), kind: "message", from: "builder", to: "lead", text: spoof }];
  });
  const body = feed.locator(".board-message-body");
  await body.getByText("Pay to gnp.exe now", { exact: true }).waitFor();
  assert.deepEqual(await body.allTextContents(), ["Pay to gnp.exe now"]);
  await team.locator('[data-agent-card][data-focus-group="builder"]')
    .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true }).click();
  const thread = drawerOf(board).locator("[data-thread]");
  await thread.getByText("Pay to gnp.exe now", { exact: true }).waitFor();
  assert.deepEqual(await thread.locator(".board-message-body").allTextContents(), ["Pay to gnp.exe now"]);
});

test("Agent Board conversation folds routine events and never folds blocked results or undelivered briefs", async (t) => {
  const task = standalone(1, "Check release notes", "builder");
  const { page, feed } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(9), kind: "joined", name: "lead", pane: agentPanes[0] },
      { sequence: 2, at_ms: minutesAgo(8), kind: "joined", name: "builder", pane: agentPanes[1] },
      { sequence: 3, at_ms: minutesAgo(7), kind: "orchestrator_selected", name: "lead" },
      { sequence: 4, at_ms: minutesAgo(6), kind: "task_proposed", task },
      { sequence: 5, at_ms: minutesAgo(5), kind: "task_finished", name: "builder", task: task.id, outcome: "blocked",
        result: "\nWaiting for review\nline two\nline three\nline four" },
      { sequence: 6, at_ms: minutesAgo(4), kind: "brief_undelivered", name: "builder", brief: "You are builder." },
      { sequence: 7, at_ms: minutesAgo(3), kind: "orchestrator_selected", name: "lead" },
    ];
  });
  const fold = feed.locator(".board-fold");
  await fold.first().waitFor();
  assert.equal(await fold.count(), 1, "a run folds; a lone routine event does not");
  const describe = await page.evaluate(async (event) => (await import("/workbench-agent-conversation.js"))
    .describeAgentEvent(event), { kind: "joined", name: "lead" });
  assert.equal(await fold.locator(".board-fold-line").textContent(),
    await pageCopy(page, "eventLine", minutesAgo(9), describe + " · 2 more events"));
  const toggle = fold.getByRole("button", { name: copyFixture.fold_toggle[0].text, exact: true });
  assert.equal(await toggle.getAttribute("aria-expanded"), "false");
  await toggle.click();
  const hide = fold.getByRole("button", { name: copyFixture.fold_toggle[2].text, exact: true });
  assert(await hide.evaluate((node) => node === document.activeElement), "the toggle keeps focus");
  assert.equal(await hide.getAttribute("aria-expanded"), "true");
  assert.deepEqual(await feed.locator(".board-event").allTextContents(), [
    await pageCopy(page, "eventLine", minutesAgo(8), "Agent joined · builder"),
    await pageCopy(page, "eventLine", minutesAgo(7), "Orchestrator selected · lead"),
    await pageCopy(page, "eventLine", minutesAgo(6), "Task proposed · Check release notes → builder"),
    await pageCopy(page, "eventLine", minutesAgo(4), "Brief not delivered · builder"),
    await pageCopy(page, "eventLine", minutesAgo(3), "Orchestrator selected · lead"),
  ]);
  // The blocked result is a card: its pill, goal, time, first lines, Details and Follow-up task.
  const card = feed.getByRole("article", { name: copyFixture.result_card[1].label.replace("reviewer", "builder"), exact: true });
  assert.deepEqual(await card.locator("[data-state-pill], .board-result-goal, .board-meta, .board-result-line")
    .allTextContents(), ["Blocked", await pageCopy(page, "clock", minutesAgo(5)), "Check release notes",
    "Waiting for review", "line two", "line three"]);
  for (const name of [labels.details, labels.follow_up_task]) {
    assert.equal(await card.getByRole("button", { name, exact: true }).getAttribute("aria-description"), "Blocked · builder");
  }
  await feed.getByRole("button", { name: labels.copy_brief, exact: true }).waitFor();
  await card.getByRole("button", { name: labels.details, exact: true }).click();
  await page.locator("#board-drawer-content").getByText(/Waiting for review/).waitFor();
});

test("Agent Board conversation updates shown rows in place as runs grow and the window drops old events", async (t) => {
  // A run of three at the top, 506 messages, then one lone routine event: 510 events, near the
  // 512 the browser keeps.
  const routine = (sequence) => ({ sequence, kind: "orchestrator_selected", name: "lead" });
  const message = (sequence) => ({ sequence, kind: "message", from: "lead", to: "builder", text: "Note " + sequence });
  const { page, feed, state } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.recent = [1, 2, 3].map(routine);
    for (let sequence = 4; sequence <= 509; sequence++) state.board.recent.push(message(sequence));
    state.board.recent.push(routine(510));
  });
  await feed.getByText("Note 509", { exact: true }).waitFor();
  await page.waitForFunction(() => !boardView.timelineRead);
  assert.equal(await feed.locator(":scope > li").count(), 508);
  // Marks every shown row, then records which top-level rows a refresh inserts or removes and
  // which rows it touches inside.
  const step = async (event, change) => {
    await page.evaluate(() => {
      const list = document.getElementById("board-feed");
      [...list.children].forEach((node, index) => { node.mark ??= "row-" + index; });
      window.feedChanges = { added: [], removed: [], touched: new Set() };
      window.feedObserver?.disconnect();
      window.feedObserver = new MutationObserver((records) => {
        for (const record of records) {
          if (record.target === list) {
            for (const node of record.addedNodes) window.feedChanges.added.push(node.textContent);
            for (const node of record.removedNodes) window.feedChanges.removed.push(node.mark ?? node.textContent);
          } else {
            const row = (record.target.nodeType === Node.TEXT_NODE ? record.target.parentElement : record.target).closest("#board-feed > li");
            window.feedChanges.touched.add(row?.mark ?? "new");
          }
        }
      });
      window.feedObserver.observe(list, { childList: true, subtree: true, characterData: true, attributes: true });
      window.feedMarks = [...list.children].map((node) => node.mark);
    });
    state.board.recent.push(event);
    await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
    await page.waitForFunction((sequence) => !boardView.timelineRead &&
      boardView.timeline?.events.at(-1)?.sequence === sequence, event.sequence);
    await change();
    const result = await page.evaluate(() => {
      const list = document.getElementById("board-feed");
      return { ...window.feedChanges, touched: [...window.feedChanges.touched],
        kept: window.feedMarks.filter((mark) => [...list.children].some((node) => node.mark === mark)).length,
        marks: window.feedMarks.length };
    });
    return result;
  };
  const fold = feed.locator(".board-fold");
  // The lone event becomes a run: its row turns into the fold, nothing is inserted.
  let changes = await step(routine(511), () => fold.nth(1).waitFor());
  assert.deepEqual(changes.added, []);
  assert.deepEqual(changes.removed, []);
  assert.equal(changes.kept, changes.marks);
  assert.deepEqual(changes.touched, ["row-507"]);
  // The run grows: only its fold line and toggle change.
  changes = await step(routine(512), () => fold.nth(1).getByRole("button", { name: copyFixture.fold_toggle[0].text, exact: true }).waitFor());
  assert.deepEqual([changes.added, changes.removed, changes.touched], [[], [], ["row-507"]]);
  assert.equal(changes.kept, changes.marks);
  // A new message pushes the oldest event out of the 512 the browser keeps: the top run keeps its
  // row with one event fewer, and only the message is inserted.
  changes = await step(message(513), () => feed.getByText("Note 513", { exact: true }).waitFor());
  assert.deepEqual(changes.added, [await feed.locator(":scope > li").last().textContent()]);
  assert.deepEqual(changes.removed, []);
  assert.deepEqual(changes.touched, ["row-0"]);
  assert.equal(changes.kept, changes.marks);
  assert.equal(await page.evaluate(() => boardView.timeline.events[0].sequence), 2);
  // Once the run is down to one event its row reads as that event; nothing else is redrawn.
  changes = await step(message(514), () =>
    page.waitForFunction(() => document.querySelectorAll("#board-feed .board-fold").length === 1));
  assert.deepEqual(changes.removed, []);
  assert.equal(changes.added.length, 1);
  assert.deepEqual(changes.touched, ["row-0"]);
  assert.equal(changes.kept, changes.marks);
});

test("Agent Board sends a plain message to the team and an @name message to one agent as the person", async (t) => {
  const { page, feed, compose, calls, conversation } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  assert.equal(await compose.getAttribute("placeholder"), labels.compose_placeholder);
  await compose.fill("Rerun the suite");
  await page.keyboard.press("Enter");
  await feed.getByText("Rerun the suite", { exact: true }).waitFor();
  assert.equal(await compose.inputValue(), "", "a sent message leaves the box empty");
  await compose.fill("  @builder   rerun it  ");
  await conversation.getByRole("button", { name: labels.send_message, exact: true }).click();
  await feed.getByText("rerun it", { exact: true }).waitFor();
  assert.deepEqual(sends(calls), [
    { action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "the team", text: "Rerun the suite" },
    { action: "agent.send", workspace_id: fixture.workspace, from: "the person", to: "builder", text: "rerun it" },
  ]);
  // The fixture records messages without a time.
  assert.deepEqual(await feed.locator(".board-message-meta").allTextContents(), ["you → team", "you → builder"]);
  // Nothing to send sends nothing.
  await compose.fill("@lead");
  await page.keyboard.press("Enter");
  await compose.fill("   ");
  await page.keyboard.press("Enter");
  assert.equal(sends(calls).length, 2);
});

test("Agent Board sends a message once when Send is pressed again while it is in flight", async (t) => {
  const { page, feed, compose, calls, conversation, state } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  state.agentBeforeRequest = ({ action }) => action === "agent.send" ? held.then(() => null) : null;
  await compose.fill("Rerun the suite");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => boardView.writing);
  await page.keyboard.press("Enter");
  await conversation.getByRole("button", { name: labels.send_message, exact: true }).click();
  release();
  await feed.getByText("Rerun the suite", { exact: true }).waitFor();
  await page.waitForFunction(() => !boardView.writing);
  assert.equal(sends(calls).length, 1, "the team gets the message once");
  assert.equal(state.board.recent.filter(({ kind }) => kind === "message").length, 1);
});

test("Agent Board refuses an @name that is not on the board", async (t) => {
  const { page, compose, calls, conversation } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0)];
  });
  await compose.fill("@builder-9 rerun");
  await page.keyboard.press("Enter");
  const refusal = conversation.getByText(copyFixture.unknown_agent[0].text, { exact: true });
  await refusal.waitFor();
  assert.deepEqual(sends(calls), []);
  assert.equal(await compose.inputValue(), "@builder-9 rerun", "the draft stays to correct");
  // A message that sends clears the refusal.
  await compose.fill("@lead rerun");
  await page.keyboard.press("Enter");
  await refusal.waitFor({ state: "hidden" });
  await conversation.getByRole("log").getByText("rerun", { exact: true }).waitFor();
  assert.equal(sends(calls).length, 1);
});

test("Agent Board conversation agent filter shows both directions and results", async (t) => {
  const first = standalone(1, "Write the patch", "builder");
  const second = standalone(2, "Check release notes", "docs");
  const { page, feed, conversation, team } = await openConversation(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1), agent("docs", 2)];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(9), kind: "task_proposed", task: first },
      { sequence: 2, at_ms: minutesAgo(8), kind: "task_proposed", task: second },
      { sequence: 3, at_ms: minutesAgo(7), kind: "message", from: "lead", to: "builder", text: "To builder" },
      { sequence: 4, at_ms: minutesAgo(6), kind: "message", from: "builder", to: "lead", text: "From builder" },
      { sequence: 5, at_ms: minutesAgo(5), kind: "message", from: "docs", to: "lead", text: "From docs" },
      { sequence: 6, at_ms: minutesAgo(4), kind: "task_finished", name: "builder", task: first.id, outcome: "completed",
        result: "Patched" },
      { sequence: 7, at_ms: minutesAgo(3), kind: "task_finished", name: "docs", task: second.id, outcome: "completed",
        result: "Checked" },
    ];
  });
  await feed.getByText("From docs", { exact: true }).waitFor();
  const filters = conversation.locator("#board-conversation-filters");
  assert.deepEqual(await filters.getByRole("button").allTextContents(), [
    labels.filter_all, labels.filter_messages, labels.filter_results, copyFixture.agent_picker_label[0].text,
  ]);
  const picker = filters.getByRole("button", { name: copyFixture.agent_picker_label[0].text, exact: true });
  // Escape closes the open picker and stays on the board.
  await picker.click();
  await page.keyboard.press("Escape");
  assert.equal(await picker.getAttribute("aria-expanded"), "false");
  assert(await picker.evaluate((node) => node === document.activeElement));
  await picker.click();
  assert.equal(await picker.getAttribute("aria-expanded"), "true");
  assert.deepEqual(await conversation.locator("#board-conversation-agents").getByRole("button").allTextContents(),
    [labels.everyone, "builder", "docs", "lead"]);
  await conversation.locator("#board-conversation-agents").getByRole("button", { name: "builder", exact: true }).click();
  const chosen = filters.getByRole("button", { name: "Agent · builder", exact: true });
  assert(await chosen.evaluate((node) => node === document.activeElement), "a choice returns focus to the picker");
  assert.equal(await chosen.getAttribute("aria-expanded"), "false");
  const shown = () => feed.locator(".board-message-body, article").evaluateAll((items) =>
    items.map((item) => item.getAttribute("aria-label") ?? item.textContent));
  assert.deepEqual(await shown(), ["To builder", "From builder", "Completed · builder · Write the patch"]);
  await filters.getByRole("button", { name: labels.filter_results, exact: true }).click();
  assert.deepEqual(await shown(), ["Completed · builder · Write the patch"]);
  await filters.getByRole("button", { name: labels.filter_messages, exact: true }).click();
  assert.deepEqual(await shown(), ["To builder", "From builder"]);
});

test("Agent Board conversation box shows its whole placeholder on a wide board and fits a phone", async (t) => {
  const { page, board } = await openMissionBoard(t, mission.viewport.wide);
  const measure = () => page.evaluate(() => {
    const field = document.getElementById("board-compose-text");
    const form = document.getElementById("board-compose");
    const send = document.getElementById("board-compose-send");
    const column = document.getElementById("board-conversation");
    const style = getComputedStyle(field);
    const probe = document.createElement("span");
    probe.style.font = style.font;
    Object.assign(probe.style, { whiteSpace: "pre", display: "inline-block", position: "absolute" });
    probe.textContent = field.placeholder;
    document.body.append(probe);
    const placeholder = probe.getBoundingClientRect().width;
    probe.remove();
    const room = field.clientWidth - parseFloat(style.paddingInlineStart) - parseFloat(style.paddingInlineEnd);
    const rect = (node) => node.getBoundingClientRect();
    return { placeholder, room, field: rect(field).width, column: column.clientWidth,
      formRight: rect(form).right, sendRight: rect(send).right, columnRight: rect(column).right,
      overflow: document.documentElement.scrollWidth - document.documentElement.clientWidth };
  });
  await board.locator("#board-compose-text").waitFor();
  const wide = await measure();
  assert(wide.room >= wide.placeholder, `the placeholder fits: ${JSON.stringify(wide)}`);
  assert(wide.sendRight <= wide.columnRight + 0.5, `Send stays in the column: ${JSON.stringify(wide)}`);
  await page.setViewportSize(mission.viewport.compact);
  await page.waitForFunction(() => document.documentElement.clientWidth === 390);
  const phone = await measure();
  assert.equal(phone.overflow, 0, `the page does not scroll sideways: ${JSON.stringify(phone)}`);
  assert(phone.sendRight <= phone.columnRight + 0.5, `Send stays in the column: ${JSON.stringify(phone)}`);
  assert(phone.room >= phone.placeholder, `the placeholder fits on a phone: ${JSON.stringify(phone)}`);
});

// The drawers: a task's decisions in a fixed footer, a goal's revision marks, an agent's
// terminal, thread and menu, and the policy popover. The browser mirror of the native
// controller_tests/agent_board/drawers.rs.
const drawerLabels = copyFixture.drawer_labels;
const drawerOf = (board) => board.getByRole("dialog", { name: "Details", exact: true });
const footerLabels = (drawer) => drawer.locator("#board-drawer-footer button").evaluateAll((nodes) =>
  nodes.filter((node) => node.getClientRects().length)
    .sort((a, b) => a.getBoundingClientRect().y - b.getBoundingClientRect().y ||
      a.getBoundingClientRect().x - b.getBoundingClientRect().x)
    .map((node) => node.textContent));
const focused = (locator) => locator.evaluate((node) => node === document.activeElement);

test("Agent Board task drawer keeps one primary decision in a fixed footer", async (t) => {
  const { board, needs, work, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.proposals = [standalone(1, "Review the release notes", "builder", {
      created_at_ms: minutesAgo(2), done_when: "Check each note against the release log. ".repeat(35),
    })];
    state.board.tasks = [
      standalone(2, "Queued work", "builder", { created_at_ms: minutesAgo(4) }),
      standalone(3, "Claimed work", "builder", { claimed: true, claimed_at_ms: minutesAgo(3) }),
    ];
  });
  // A short window, so the brief scrolls.
  await page.setViewportSize({ width: 1440, height: 600 });
  await needs.getByRole("button", { name: copyFixture.team_and_work_labels.review_task, exact: true }).click();
  const drawer = drawerOf(board);
  const header = drawer.locator("#board-drawer-header");
  await header.getByRole("heading", { name: "Review the release notes", exact: true }).waitFor();
  assert.equal(await header.locator("[data-state-pill]").textContent(), "Awaiting approval");
  assert.equal(await header.locator("[data-state-pill]").getAttribute("data-tone"), "waiting");
  await drawer.getByText("From lead → builder · proposed 2m ago · task 60700000", { exact: true }).waitFor();
  for (const label of [drawerLabels.done_when, drawerLabels.artifacts, drawerLabels.no_artifacts]) {
    await drawer.getByText(label, { exact: true }).waitFor();
  }
  const footer = drawer.locator("#board-drawer-footer");
  assert.deepEqual(await footerLabels(drawer), [drawerLabels.cancel_task, drawerLabels.redispatch,
    drawerLabels.reject_task, drawerLabels.approve_task]);
  // One primary decision, last, at the end of the row; every decision is sized to its label.
  const decisions = await footer.getByRole("button").evaluateAll((nodes) => nodes.map((node) => ({
    label: node.textContent, primary: node.classList.contains("primary"), ...node.getBoundingClientRect().toJSON(),
  })));
  const primary = decisions.filter((entry) => entry.primary);
  assert.deepEqual(primary.map((entry) => entry.label), [drawerLabels.approve_task]);
  assert(decisions.every((entry) => entry.x <= primary[0].x), JSON.stringify(decisions));
  assert(decisions.every((entry) => entry.width < 200), JSON.stringify(decisions));
  // The brief scrolls under the footer, which stays put and inside the drawer.
  const body = drawer.locator("#board-drawer-body");
  const before = await footer.boundingBox();
  assert(await body.evaluate((node) => node.scrollHeight > node.clientHeight), "the brief scrolls");
  await body.evaluate((node) => { node.scrollTop = node.scrollHeight; });
  assert.deepEqual(await footer.boundingBox(), before, "the footer stays put");
  const box = await drawer.boundingBox();
  assert(before.y + before.height <= box.y + box.height + 0.5, "the footer stays inside the drawer");

  // A queued task is cancelled, redispatched or claimed; a claimed one cancelled or reported.
  await drawer.getByRole("button", { name: drawerLabels.close, exact: true }).click();
  await drawer.waitFor({ state: "hidden" });
  await work.getByRole("button", { name: "Queued work", exact: true }).click();
  await header.getByRole("heading", { name: "Queued work", exact: true }).waitFor();
  assert.equal(await header.locator("[data-state-pill]").textContent(), "Queued");
  assert.deepEqual(await footerLabels(drawer), [drawerLabels.cancel_task, drawerLabels.redispatch, drawerLabels.claim_next]);
  await work.page().keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  await work.getByRole("button", { name: "Claimed work", exact: true }).click();
  await header.getByRole("heading", { name: "Claimed work", exact: true }).waitFor();
  assert.equal(await header.locator("[data-state-pill]").textContent(), "In progress");
  assert.deepEqual(await footerLabels(drawer), [drawerLabels.cancel_task, drawerLabels.report_result]);
});

test("Agent Board task drawer wraps decisions that do not fit and keeps them inside a compact drawer", async (t) => {
  const { board, needs, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", null)];
    state.board.proposals = [standalone(1, "Review the release notes", "builder", { created_at_ms: minutesAgo(2) })];
  });
  await page.setViewportSize({ width: 320, height: 700 });
  await needs.getByRole("button", { name: copyFixture.team_and_work_labels.review_task, exact: true }).click();
  const drawer = drawerOf(board);
  // An offline agent's proposal says the task waits, and can still go to someone else.
  await drawer.getByText(copyFixture.offline_note[0].text.replace("reviewer", "builder"), { exact: true }).waitFor();
  const box = await drawer.boundingBox();
  const decisions = await drawer.locator("#board-drawer-footer").getByRole("button").evaluateAll((nodes) =>
    nodes.map((node) => node.getBoundingClientRect().toJSON()));
  assert.equal(decisions.length, 4);
  for (const decision of decisions) {
    assert(decision.x >= box.x - 0.5 && decision.right <= box.x + box.width + 0.5, JSON.stringify([decision, box]));
  }
  assert(new Set(decisions.map(({ y }) => Math.round(y))).size > 1, "the decisions wrap onto another row");
});

test("Agent Board goal drawer marks new and changed tasks against the previous revision", async (t) => {
  const patch = { id: "patch", assignee: "builder", goal: "Write the patch", access: "write", done_when: "Tests pass",
    dependencies: [], expected_outputs: [] };
  const review = { id: "review", assignee: "reviewer", goal: "Review the patch", access: "read",
    done_when: "A verdict is recorded", dependencies: ["patch"], expected_outputs: [] };
  const { board, page, state, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1), agent("reviewer", 2)];
    state.plans.lead = "lead";
    state.plans.active = {
      id: "60800000-0000-4000-8000-000000000003", lead: "lead", team: ["builder", "reviewer"], goal: "Ship 0.0.49",
      status: "awaiting_approval", revision: 3, approval: null, feedback: null, cancellation_reason: null,
      previous_tasks: [patch],
      tasks: [{ spec: { ...patch, done_when: "The full suite passes" }, status: "waiting_on_prerequisites",
        attempts: [], recoveries: [] },
      { spec: review, status: "waiting_on_prerequisites", attempts: [], recoveries: [] }],
    };
  });
  const goalLine = board.locator("#board-goal-line");
  await goalLine.getByText(/^Goal · Ship 0\.0\.49/).waitFor();
  await goalLine.click();
  const drawer = drawerOf(board);
  const header = drawer.locator("#board-drawer-header");
  await header.getByRole("heading", { name: "Ship 0.0.49", exact: true }).waitFor();
  assert.equal(await header.locator("[data-state-pill]").textContent(), "Revision 3 awaits you");
  await drawer.getByText("Changed since revision 2: task 1 changed, task 2 added.", { exact: true }).waitFor();
  const table = drawer.getByRole("table");
  // The mark column's heading is visually hidden but present, so every cell has a header.
  assert.deepEqual(await table.getByRole("columnheader").allTextContents(), [...drawerLabels.goal_table, copyFixture.goal_mark_column]);
  const row = (goal) => table.getByRole("row").filter({ has: page.getByRole("button", { name: goal, exact: true }) });
  assert.deepEqual(await row("Write the patch").getByRole("cell").allTextContents(),
    ["1", "Write the patch", "builder", "Write", "", "changed"]);
  assert.deepEqual(await row("Review the patch").getByRole("cell").allTextContents(),
    ["2", "Review the patch", "reviewer", "Read-only", "1", "new"]);
  // The review's decisions sit in the footer, the approval last.
  assert.deepEqual(await footerLabels(drawer), [drawerLabels.send_back, "Approve revision 3"]);
  // History switches to the goals and back.
  await header.getByRole("button", { name: drawerLabels.history, exact: true }).click();
  await header.getByRole("heading", { name: "Goals", exact: true }).waitFor();
  await header.getByRole("button", { name: drawerLabels.back_to_plan, exact: true }).click();
  await header.getByRole("heading", { name: "Ship 0.0.49", exact: true }).waitFor();
  // A task's goal opens its details; Back to plan returns.
  await row("Review the patch").getByRole("button", { name: "Review the patch", exact: true }).click();
  await header.getByRole("heading", { name: "Review the patch", exact: true }).waitFor();
  await header.getByRole("button", { name: drawerLabels.back_to_plan, exact: true }).click();
  await header.getByRole("heading", { name: "Ship 0.0.49", exact: true }).waitFor();
  // A decision on a revision that changed meanwhile is refused as stale.
  state.plans.active.revision = 4;
  await drawer.locator("#board-drawer-footer").getByRole("button", { name: "Approve revision 3", exact: true }).click();
  await board.getByText("The plan revision changed. Review the latest plan before continuing.", { exact: true }).waitFor();
  assert(!calls.some(({ request }) => request.action === "agent.plan.apply"), "a stale decision sends nothing");
  // Close returns focus to the goal line.
  await header.getByRole("button", { name: drawerLabels.close, exact: true }).click();
  await drawer.waitFor({ state: "hidden" });
  assert(await focused(goalLine));
});

test("Agent Board agent drawer keeps one terminal read outstanding when it reopens", async (t) => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(() => release());
  let reads = 0;
  const { board, team, page, state } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.terminalTail = async (pane) => {
      if (pane !== agentPanes[1]) return null;
      reads += 1;
      await held;
      return ["stale line"];
    };
  });
  const details = team.locator('[data-agent-card][data-focus-group="builder"]')
    .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true });
  await details.click();
  const drawer = drawerOf(board);
  await poll(() => reads === 1);
  // Closed and reopened while the first read is pending: no second read starts.
  await page.keyboard.press("Escape");
  await details.click();
  await drawer.locator("#board-drawer-header").getByRole("heading", { name: "builder", exact: true }).waitFor();
  await page.waitForTimeout(300);
  assert.equal(reads, 1);
  // The pending reply belongs to the closed drawer: it is dropped, and the reopened drawer reads again.
  state.terminalTail = async () => ["fresh line"];
  release();
  await drawer.locator("[data-terminal-tail]").getByText("fresh line", { exact: true }).waitFor();
  assert.equal(await drawer.getByText("stale line", { exact: true }).count(), 0);
});

test("Agent Board agent drawer claims next for an agent that already holds a task", async (t) => {
  const busy = { id: "60700000-0000-4000-8000-0000000000c1", from: "lead", to: "builder", goal: "Finish the patch",
    done_when: "", artifacts: [], claimed: true };
  const queued = { ...busy, id: "60700000-0000-4000-8000-0000000000c2", goal: "Write the notes", claimed: false };
  const { board, team, page, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
    state.board.tasks = [busy, queued];
  });
  await team.locator('[data-agent-card][data-focus-group="builder"]')
    .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true }).click();
  const drawer = drawerOf(board);
  // As natively, the drawer sends the claim; the daemon answers with the task already claimed.
  await drawer.getByRole("button", { name: drawerLabels.claim_next, exact: true }).click();
  await poll(() => calls.some(({ request }) => request.action === "agent.claim" && request.name === "builder"));
  await board.getByText("Claimed Finish the patch.", { exact: true }).waitFor();
  assert.equal(await page.getByText(/participant/i).count(), 0);
});

test("Agent Board agent drawer shows the terminal tail, the thread and the actions menu", async (t) => {
  // Fifteen rows of output between blank ones, one with a bidi override in it.
  let rows = ["", "", "", ...Array.from({ length: 15 }, (_, index) => "line " + (index + 1)), "", "   "];
  rows[10] = "line 8\u202E";
  let tailReads = 0;
  let sendDelay = null;
  const { board, team, page, state, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1, { client: "codex", model: "gpt-5",
      last_output_at: minutesAgo(2) })];
    state.board.recent = [
      { sequence: 1, at_ms: minutesAgo(9), kind: "message", from: "builder", to: "the person", text: "Ready to start" },
      { sequence: 2, at_ms: minutesAgo(8), kind: "message", from: "lead", to: "docs", text: "Not about builder" },
    ];
    state.terminalTail = (pane) => {
      if (pane !== agentPanes[1]) return null;
      tailReads += 1;
      return rows;
    };
    state.agentBeforeRequest = async (request) => {
      if (request.action === "agent.send" && sendDelay) await sendDelay;
    };
  });
  const card = team.locator('[data-agent-card][data-focus-group="builder"]');
  const details = card.getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true });
  await details.click();
  const drawer = drawerOf(board);
  const header = drawer.locator("#board-drawer-header");
  await header.getByRole("heading", { name: "builder", exact: true }).waitFor();
  assert.equal(await header.locator("[data-state-pill]").textContent(), "Idle");
  const close = header.getByRole("button", { name: drawerLabels.close, exact: true });
  assert(await focused(close), "the drawer opens on Close");
  await drawer.getByText("Codex · gpt-5 · active 2m ago", { exact: true }).waitFor();
  await drawer.getByRole("button", { name: drawerLabels.open_terminal, exact: true }).waitFor();
  for (const section of [drawerLabels.section_terminal, drawerLabels.section_tasks, drawerLabels.section_thread]) {
    await drawer.getByRole("heading", { name: section, exact: true }).waitFor();
  }
  // The last 12 rows with output, cleaned of the bidi override.
  const tail = drawer.locator("[data-terminal-tail] > *");
  await page.waitForFunction(() => document.querySelectorAll("[data-terminal-tail] > *").length === 12);
  assert.deepEqual(await tail.allTextContents(), Array.from({ length: 12 }, (_, index) => "line " + (index + 4)));
  assert.equal(await tail.first().evaluate((node) => getComputedStyle(node).fontFamily.includes("mono")), true);
  // Two seconds later it reads again, and only the terminal; focus stays where it was.
  const reads = tailReads;
  rows = [...rows.slice(0, -2), "line 16"];
  await drawer.getByText("line 16", { exact: true }).waitFor({ timeout: 5000 });
  assert(tailReads > reads);
  assert(await focused(close), "a refresh leaves focus alone");
  // A failed read says why.
  state.terminalTail = () => ({ error: "Pane not found" });
  await drawer.getByText(copyFixture.tail_failed[0].text.replace("pane not found", "Pane not found"), { exact: true })
    .waitFor({ timeout: 5000 });

  // The thread: messages to and from builder, with what its inbox read adds.
  assert(calls.some(({ request }) => request.action === "agent.inbox" && request.name === "builder"));
  const thread = drawer.locator("[data-thread]");
  await thread.getByText("Ready to start", { exact: true }).waitFor();
  assert.equal(await thread.getByText("Not about builder", { exact: true }).count(), 0);
  // The box sends as the person to builder, one message at a time.
  const box = drawer.getByPlaceholder(copyFixture.thread_placeholder[0].text, { exact: true });
  await box.fill("Run the tests again");
  let release;
  sendDelay = new Promise((resolve) => { release = resolve; });
  const send = drawer.locator("#board-drawer-footer").getByRole("button", { name: drawerLabels.send_message, exact: true });
  await send.click();
  await send.click();
  release();
  await thread.getByText("Run the tests again", { exact: true }).waitFor();
  const sends = calls.filter(({ request }) => request.action === "agent.send");
  assert.deepEqual(sends.map(({ request }) => [request.from, request.to, request.text]),
    [["the person", "builder", "Run the tests again"]]);
  assert.equal(await box.inputValue(), "");

  // More actions: Make orchestrator, Pause nudges and Remove from board.
  const more = drawer.getByRole("button", { name: drawerLabels.more_actions, exact: true });
  assert.equal(await more.getAttribute("aria-haspopup"), "menu");
  await more.click();
  assert.equal(await more.getAttribute("aria-expanded"), "true");
  const menu = drawer.getByRole("menu");
  assert.deepEqual(await menu.getByRole("menuitem").allTextContents(),
    [drawerLabels.make_orchestrator, drawerLabels.pause_nudges, drawerLabels.remove_from_board]);
  assert(await focused(menu.getByRole("menuitem").first()), "the menu opens on its first item");
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  assert(await focused(more), "Escape closes the menu first and returns to its button");
  assert(await drawer.isVisible());
  await more.click();
  await menu.getByRole("menuitem", { name: drawerLabels.make_orchestrator, exact: true }).click();
  await board.getByText("Orchestrator selected.", { exact: true }).waitFor();
  assert.equal(state.board.orchestrator, "builder");
  await more.click();
  assert.deepEqual(await menu.getByRole("menuitem").allTextContents(),
    [drawerLabels.pause_nudges, drawerLabels.remove_from_board]);
});

test("Agent Board removes an agent in two steps from its drawer", async (t) => {
  const { board, team, page, state, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1), agent("docs", 2)];
    state.board.tasks = [standalone(1, "Write the docs", "docs")];
  });
  const open = async (name) => {
    await team.locator(`[data-agent-card][data-focus-group="${name}"]`)
      .getByRole("button", { name: copyFixture.conversation_labels.details + " · " + name, exact: true }).click();
    await drawerOf(board).locator("#board-drawer-header").getByRole("heading", { name, exact: true }).waitFor();
  };
  const drawer = drawerOf(board);
  const more = drawer.getByRole("button", { name: drawerLabels.more_actions, exact: true });
  // An agent with work cannot be removed, and the menu says why.
  await open("docs");
  await more.click();
  const blocked = drawer.getByRole("menuitem", { name: drawerLabels.remove_from_board, exact: true });
  assert.equal(await blocked.isDisabled(), true);
  await drawer.getByText(drawerLabels.remove_blocked_by_tasks, { exact: true }).waitFor();
  await page.keyboard.press("Escape");

  await open("builder");
  await more.click();
  await drawer.getByRole("menuitem", { name: drawerLabels.remove_from_board, exact: true }).click();
  // The first step only asks.
  await drawer.getByText(copyFixture.remove_question[0].text, { exact: true }).waitFor();
  const keep = drawer.getByRole("button", { name: drawerLabels.keep, exact: true });
  assert(await focused(keep), "the question opens on Keep");
  assert(!calls.some(({ request }) => request.action === "agent.leave"));
  await keep.click();
  await drawer.getByText(copyFixture.remove_question[0].text, { exact: true }).waitFor({ state: "hidden" });
  assert(await focused(more));
  await more.click();
  await drawer.getByRole("menuitem", { name: drawerLabels.remove_from_board, exact: true }).click();
  const remove = drawer.getByRole("button", { name: copyFixture.remove_agent[0].text, exact: true });
  assert(await remove.evaluate((node) => node.classList.contains("danger")));
  await remove.click();
  // The removed agent's drawer closes with it.
  await drawer.waitFor({ state: "hidden" });
  await team.locator('[data-agent-card][data-focus-group="builder"]').waitFor({ state: "detached" });
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.leave").map(({ request }) => request.name),
    ["builder"]);
  assert.equal(state.board.participants.some(({ name }) => name === "builder"), false);
});

test("Agent Board policy chip opens a popover that saves the approval mode", async (t) => {
  const { board, page, state, calls } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0)];
  });
  const chip = board.getByRole("button", { name: copyFixture.policy_chip[0].text, exact: true });
  await chip.waitFor();
  assert.equal(await chip.getAttribute("aria-expanded"), "false");
  assert.equal(await chip.getAttribute("aria-haspopup"), "dialog");
  await chip.click();
  assert.equal(await chip.getAttribute("aria-expanded"), "true");
  const popover = board.getByRole("dialog", { name: drawerLabels.policy_title, exact: true });
  await popover.waitFor();
  for (const { text } of copyFixture.policy_description) await popover.getByText(text, { exact: true }).waitFor();
  const required = popover.getByRole("button", { name: "Require approval", exact: true });
  const direct = popover.getByRole("button", { name: "Direct dispatch", exact: true });
  assert.equal(await required.getAttribute("aria-pressed"), "true");
  assert(await focused(required), "the popover opens on the current choice");
  // Tab stays inside the open popover.
  for (let step = 0; step < 6; step += 1) {
    await page.keyboard.press(step % 2 ? "Shift+Tab" : "Tab");
    assert(await popover.evaluate((node) => node.contains(document.activeElement)), "focus stays in the popover");
  }
  for (let step = 0; step < 5; step += 1) {
    await page.keyboard.press("Tab");
    assert(await popover.evaluate((node) => node.contains(document.activeElement)), "Tab wraps inside the popover");
  }
  // Cancel drops the choice and returns to the chip.
  await direct.click();
  assert.equal(await direct.getAttribute("aria-pressed"), "true");
  await popover.getByRole("button", { name: drawerLabels.cancel, exact: true }).click();
  await popover.waitFor({ state: "hidden" });
  assert.equal(await chip.getAttribute("aria-expanded"), "false");
  assert(await focused(chip));
  assert(!calls.some(({ request }) => request.action === "agent.set_approval_mode"));
  await chip.click();
  assert.equal(await required.getAttribute("aria-pressed"), "true", "a cancelled choice is gone");
  await direct.click();
  await popover.getByRole("button", { name: drawerLabels.save_approval_mode, exact: true }).click();
  await popover.waitFor({ state: "hidden" });
  const saved = board.getByRole("button", { name: copyFixture.policy_chip[1].text, exact: true });
  await saved.waitFor();
  assert(await focused(saved), "a saved policy returns to the chip");
  assert.equal(state.board.mode, "auto_start");
  assert.deepEqual(calls.filter(({ request }) => request.action === "agent.set_approval_mode")
    .map(({ request }) => request.mode), ["auto_start"]);
  // The old policy box is gone from the Team column.
  assert.equal(await board.locator("#board-team [data-board-policy]").count(), 0);
});

test("Agent Board Escape closes the popover, then the drawer, and restores focus", async (t) => {
  const { board, team, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  const details = team.locator('[data-agent-card][data-focus-group="builder"]')
    .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder", exact: true });
  await details.click();
  const drawer = drawerOf(board);
  await drawer.locator("#board-drawer-header").getByRole("heading", { name: "builder", exact: true }).waitFor();
  // What the drawer covers leaves the tab order.
  assert.deepEqual(await page.evaluate(() => ["board-needs", "board-flow"].map((id) => document.getElementById(id).inert)),
    [true, true]);
  const chip = board.locator("#board-policy-chip");
  await chip.click();
  const popover = board.getByRole("dialog", { name: drawerLabels.policy_title, exact: true });
  await popover.waitFor();
  await page.keyboard.press("Escape");
  await popover.waitFor({ state: "hidden" });
  assert(await focused(chip), "the popover returns focus to the chip");
  assert(await drawer.isVisible(), "the drawer stays");
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await focused(details), "the drawer returns focus to Details");
  assert(await board.isVisible(), "Escape closes the drawer before it leaves the board");
});

test("Agent Board header keeps its first two actions and moves the rest into More actions on a narrow board", async (t) => {
  const { board, page, state } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  const actions = board.locator("#board-header-actions");
  const shown = () => actions.locator(":scope button").evaluateAll((nodes) => nodes
    .filter((node) => node.getClientRects().length && !node.closest("[role=menu]"))
    .map((node) => node.getAttribute("aria-label") ?? node.textContent.trim()));
  // The header draws its actions over more than one frame, so read it until it settles.
  const shows = async (expected) => {
    let last;
    for (let i = 0; i < 100; i++) {
      last = await shown();
      if (JSON.stringify(last) === JSON.stringify(expected)) return;
      await new Promise((resolve) => setTimeout(resolve, 30));
    }
    assert.deepEqual(last, expected);
  };
  // Wide: every action in the header, no menu.
  await page.setViewportSize({ width: 1600, height: 900 });
  await actions.getByRole("button", { name: "New goal", exact: true }).waitFor();
  // In the native order: Propose task, New goal, the team actions, Refresh board.
  const team = [teamLabels.start_a_team, teamLabels.add_an_agent];
  await shows(["Propose task", "New goal", ...team, drawerLabels.refresh_board]);
  // Under 1200 px of board: the first two stay, the rest move into More actions.
  await page.setViewportSize({ width: 1240, height: 900 });
  const more = actions.getByRole("button", { name: drawerLabels.more_actions, exact: true });
  await more.waitFor();
  await shows(["Propose task", "New goal", drawerLabels.more_actions]);
  await more.click();
  const menu = actions.getByRole("menu");
  // The browser's way back to the terminals is the Terminals view switch above the board.
  assert.deepEqual(await menu.getByRole("menuitem").allTextContents(), [...team, drawerLabels.refresh_board]);
  assert(await focused(menu.getByRole("menuitem").first()));
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  assert(await focused(more));
  // Without Propose task, the next shown action takes its place beside New goal.
  state.board.orchestrator = null;
  await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
  await actions.getByRole("button", { name: "Propose task", exact: true }).waitFor({ state: "hidden" });
  await shows(["New goal", team[0], drawerLabels.more_actions]);
  // With nothing to move there is no menu at all: on the same narrow board, while the board is
  // read again the team actions wait for it, which leaves two actions.
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  t.after(release);
  state.agentBeforeRequest = (request) => request.action === "agent.board" ? held : undefined;
  await page.locator("#workspace-views").getByRole("button", { name: "Terminals", exact: true }).click();
  await page.getByRole("button", { name: "Agent Board", exact: true }).click();
  await actions.getByRole("button", { name: drawerLabels.refresh_board, exact: true }).waitFor();
  assert(await board.evaluate((node) => node.getBoundingClientRect().width < 1200));
  assert.equal(await more.isVisible(), false);
  await shows(["New goal", drawerLabels.refresh_board]);
  release();
  await more.waitFor();
});

test("Agent Board header menu and popovers close on an outside click and mirror disabled actions", async (t) => {
  const { board, page } = await openTeamBoard(t, (state) => {
    state.board.participants = [agent("lead", 0), agent("builder", 1)];
  });
  const actions = board.locator("#board-header-actions");
  await page.setViewportSize({ width: 1240, height: 900 });
  const more = actions.getByRole("button", { name: drawerLabels.more_actions, exact: true });
  await more.waitFor();
  // Item 50: the menu's items follow their controls' disabled state.
  await page.evaluate(() => { document.getElementById("board-add-agent").disabled = true; });
  await more.click();
  const menu = actions.getByRole("menu");
  const add = menu.getByRole("menuitem", { name: teamLabels.add_an_agent, exact: true });
  await add.waitFor();
  assert.equal(await add.isDisabled(), true);
  assert.equal(await menu.getByRole("menuitem", { name: drawerLabels.refresh_board, exact: true }).isDisabled(), false);
  // A click elsewhere closes it, without taking focus back from what was clicked.
  await board.locator("#board-team-heading").click();
  await menu.waitFor({ state: "hidden" });
  assert.equal(await more.getAttribute("aria-expanded"), "false");
  // The approval popover closes the same way.
  const chip = board.locator("#board-policy-chip");
  await chip.click();
  const popover = board.locator("#board-policy-popover");
  await popover.waitFor();
  await board.locator("#board-team-heading").click();
  await popover.waitFor({ state: "hidden" });
  assert.equal(await chip.getAttribute("aria-expanded"), "false");
});

test("Agent Board mission control shows a running team, its decisions, its work and the conversation", async (t) => {
  const { board, team, work, needs, page } = await openTeamBoard(t, (state) => {
    missionScene(state, { panes: [agentPanes[0], agentPanes[1], agentPanes[2], offlinePane], now: NOW });
    state.terminalTail = (pane) => pane === agentPanes[1] ? [
      "$ cargo test -p daedalus-ui agent_board", "   Compiling daedalus-ui v0.0.49",
      "running 214 tests", "test agent_board::geometry::selection_survives_resize ... ok",
      "test agent_board::geometry::wide_columns ... ok", "test result: ok. 214 passed; 0 failed",
    ] : null;
  });
  const cards = team.locator("[data-agent-card]");
  assert.deepEqual(await cards.evaluateAll((nodes) => nodes.map((node) => node.dataset.focusGroup)),
    ["lead", "builder-1", "builder-2", "reviewer"]);
  await team.getByText("Team · Release crew · 4 agents · 0 of 2 extra used", { exact: true }).waitFor();
  await needs.getByText("Plan revision 2 · 4 tasks from lead", { exact: true }).waitFor();
  await needs.getByText("Update the changelog for 0.0.49", { exact: true }).waitFor();
  for (const [column, title] of [["queued", "Check the Windows installer"], ["in_progress", "Fix selection on resize"],
    ["done", "Collect the failing tests"]]) {
    await work.locator(`[data-work-column="${column}"]`).getByText(title, { exact: true }).waitFor();
  }
  const conversation = board.getByRole("region", { name: "Conversation", exact: true });
  await conversation.getByText("Ship 0.0.49 tonight if the suite is green.", { exact: true }).waitFor();
  await conversation.getByText(/ · Agent joined · lead · 5 more events$/).waitFor();
  await captureBoardScene(page, "mission");
  await captureBoardScene(page, "compact", [["390", { width: 390, height: 780 }]]);

  const drawer = drawerOf(board);
  const header = drawer.locator("#board-drawer-header");
  await needs.getByRole("button", { name: copyFixture.team_and_work_labels.review_task, exact: true }).click();
  await header.getByRole("heading", { name: "Update the changelog for 0.0.49", exact: true }).waitFor();
  await captureBoardScene(page, "task-drawer");
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });

  await board.locator("#board-goal-line").click();
  await header.getByRole("heading", { name: "Ship 0.0.49", exact: true }).waitFor();
  await drawer.getByText("Changed since revision 1: task 1 changed, task 4 added.", { exact: true }).waitFor();
  // The words of a row share one line, and the rule below the headings spans every column.
  const table = await drawer.locator(".board-goal-table").evaluate((node) => {
    const line = (cell) => {
      const range = document.createRange();
      range.selectNodeContents(cell);
      const { top, bottom } = range.getClientRects()[0];
      return (top + bottom) / 2;
    };
    const [number, task, agent] = node.tBodies[0].rows[0].cells;
    return {
      lines: [number, task.querySelector("button"), agent].map(line),
      heading: node.tHead.rows[0].cells[5].getBoundingClientRect().right,
      right: node.getBoundingClientRect().right,
    };
  });
  assert(Math.max(...table.lines) - Math.min(...table.lines) <= 1.5, JSON.stringify(table));
  assert(Math.abs(table.heading - table.right) <= 1, JSON.stringify(table));
  await captureBoardScene(page, "goal-drawer");
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });

  await team.locator('[data-agent-card][data-focus-group="builder-1"]')
    .getByRole("button", { name: copyFixture.conversation_labels.details + " · builder-1", exact: true }).click();
  await header.getByRole("heading", { name: "builder-1", exact: true }).waitFor();
  await drawer.getByText("test result: ok. 214 passed; 0 failed", { exact: true }).waitFor();
  await captureBoardScene(page, "agent-drawer");
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });

  await board.locator("#board-policy-chip").click();
  await board.getByRole("dialog", { name: drawerLabels.policy_title, exact: true }).waitFor();
  await captureBoardScene(page, "policy", [["1440", { width: 1440, height: 900 }]]);
  await page.keyboard.press("Escape");
});

// The client labels are written once, in the board copy; the team model imports them.
test("clientLabels is defined once, in the board copy", () => {
  const fs = require("node:fs");
  const path = require("node:path");
  const web = path.join(__dirname, "../../../crates/daedalusd/src/server/web");
  const definers = fs.readdirSync(web)
    .filter((name) => name.startsWith("workbench-agent-") && name.endsWith(".js"))
    .filter((name) => /^const clientLabels\s*=/m.test(fs.readFileSync(path.join(web, name), "utf8")));
  assert.deepEqual(definers, ["workbench-agent-board-copy.js"]);
});
