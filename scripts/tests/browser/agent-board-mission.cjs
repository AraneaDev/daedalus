const assert = require("node:assert/strict");
const { test } = require("node:test");
const { fixture, secondPane, start, userWorkspace } = require("./fixture.cjs");
const copyFixture = require("../fixtures/agent-board-copy.json");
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
  const boxes = {};
  for (const name of mission.regions) {
    const region = board.getByRole("region", { name, exact: true });
    assert.equal(await region.count(), 1, name + " is one named region");
    boxes[name] = await region.boundingBox();
  }
  return boxes;
}

test("Agent Board copy matches the shared board copy fixture", async (t) => {
  const { page } = await start(t, userWorkspace);
  const failures = await page.evaluate(async ({ cases, regions }) => {
    const copy = await import("/workbench-agent-board-copy.js");
    const { describeAgentEvent } = await import("/workbench-agent-activity.js");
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
    each("recovery_detail", (entry, name) => check(name,
      copy.recoveryDetail(entry.interrupted, entry.goal, entry.writer_hold), entry.text));
    each("reconnect_detail", (entry, name) => check(name, copy.reconnectDetail(entry.assignments), entry.text));
    check("regions", [copy.REGION_NEEDS_YOU, copy.REGION_TEAM, copy.REGION_WORK, copy.REGION_CONVERSATION], regions);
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
  await page.waitForFunction(() => document.querySelector("#timeline-status")?.textContent !== "Loading activity…");
  for (const action of ["agent.board", "agent.list", "agent.timeline", "agent.inbox"]) {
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
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
  const statuses = board.locator("#timeline-status, #inbox-status");
  await board.getByRole("region", { name: "Inbox", exact: true }).getByText("Status check", { exact: true }).waitFor();
  await page.waitForFunction(() => !["Loading activity…", "Loading inbox…"].some((text) =>
    [document.getElementById("timeline-status").textContent, document.getElementById("inbox-status").textContent].includes(text)));
  const settled = await statuses.allTextContents();
  // Record every text either status shows while background refreshes run.
  await page.evaluate(() => {
    window.statusTexts = [];
    const observer = new MutationObserver(() => window.statusTexts.push(
      document.getElementById("timeline-status").textContent, document.getElementById("inbox-status").textContent));
    for (const id of ["timeline-status", "inbox-status"]) {
      observer.observe(document.getElementById(id), { childList: true, characterData: true, subtree: true });
    }
  });
  const reads = (action) => calls.filter(({ request }) => request.action === action).length;
  const [timelineReads, inboxReads] = [reads("agent.timeline"), reads("agent.inbox")];
  for (let round = 0; round < 2; round++) {
    await page.evaluate(() => document.dispatchEvent(new CustomEvent("workbench:events", { detail: { gap: true, events: [] } })));
    await page.waitForFunction(() => !boardView.timelineRead && !boardView.inboxRequest);
  }
  assert(reads("agent.timeline") > timelineReads && reads("agent.inbox") > inboxReads, "the refreshes read both");
  assert.deepEqual(await page.evaluate(() => window.statusTexts.filter((text) => text.startsWith("Loading"))), []);
  assert.deepEqual(await statuses.allTextContents(), settled);
});

test("Agent Board Needs you shows exactly three decisions and keeps that size across widths", async (t) => {
  const { page, board, state } = await openMissionBoard(t, mission.viewport.wide);
  const [lead, worker] = mission.seed.participants;
  state.board.proposals = Array.from({ length: 5 }, (_, index) => ({
    id: "40400000-0000-4000-8000-00000000001" + index, from: lead, to: worker,
    goal: "Decision " + (index + 1) + " " + "with a longer goal ".repeat(index % 2 ? 6 : 1),
    done_when: "Every region shows", artifacts: [], claimed: false,
  }));
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
  const names = await page.evaluate(() => [...document.querySelectorAll("#board-content > section, #board-flow > section")]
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
  // Routine actions share the first row; removal sits apart at the end of the card.
  const routine = await card("builder-1").locator(".board-card-actions > button").evaluateAll((nodes) =>
    nodes.map((node) => node.getBoundingClientRect().y));
  assert(routine.length >= 2 && routine.every((y) => y === routine[0]), "routine actions on one row: " + JSON.stringify(routine));
  const remove = await card("builder-1").getByRole("button", { name: "Remove participant builder-1", exact: true }).boundingBox();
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
  assert(Math.abs(cardBox.x + cardBox.width - remove.x - remove.width) <= 13, "Remove ends the card's last row");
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
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
    notes.spec.dependencies = ["review"];
    state.plans.lead = "lead";
    state.plans.active = {
      id: "60800000-0000-4000-8000-000000000002", lead: "lead", team: ["builder", "reviewer"], goal: "Ship it",
      status: "running", revision: 1, approval: null, feedback: null, cancellation_reason: null,
      tasks: [review, notes, task("tag", "lead", "Tag the release", "waiting_for_writer")],
    };
  });
  await work.getByText("Review the patch", { exact: true }).waitFor();
  const headings = work.locator("[data-work-column] h4");
  assert.deepEqual(await headings.allTextContents(), [columns[0] + " · 3", columns[1] + " · 2", columns[2] + " · 0"]);
  // Side by side at a desktop width, sharing the work equally.
  const boxes = await headings.evaluateAll((nodes) => nodes.map((node) => node.parentElement.getBoundingClientRect())
    .map(({ x, y, width }) => ({ x, y, width })));
  assert(boxes.every(({ y }) => y === boxes[0].y), JSON.stringify(boxes));
  assert(boxes[0].x < boxes[1].x && boxes[1].x < boxes[2].x);
  assert(Math.abs(boxes[0].width - boxes[2].width) < 1);
  const column = (text) => work.getByText(text, { exact: true }).first()
    .evaluate((node) => node.closest("[data-work-column]").dataset.workColumn);
  for (const text of ["Collect evidence", "builder · 5m", "Write release notes", "after task 1", "Tag the release", "waits for a writer"]) {
    assert.equal(await column(text), "queued", text);
  }
  for (const text of ["Write the patch", "builder · 14m", "› cargo build", "Review the patch", "reviewer · 2m"]) {
    assert.equal(await column(text), "in_progress", text);
  }
  assert.equal(await work.locator("[data-work-column] [data-pill]").filter({ hasText: /^Goal$/ }).count(), 3);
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
  await page.locator("#board-task-heading").getByText("Collect evidence", { exact: true }).waitFor();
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
  const drawer = board.locator("#board-result-detail");
  await drawer.getByText("Waiting for review", { exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await drawer.waitFor({ state: "hidden" });
  assert(await open.evaluate((node) => node === document.activeElement));
  // Show all in Conversation filters the conversation to results.
  await done.getByRole("button", { name: copyFixture.team_and_work_labels.show_all_in_conversation, exact: true }).click();
  const results = board.locator('#board-activity-filters [data-activity-type="results"]');
  assert.equal(await results.getAttribute("aria-pressed"), "true");
  assert(await results.evaluate((node) => node === document.activeElement));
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
  const editor = board.getByRole("region", { name: "Send a message", exact: true });
  assert.equal(await editor.getByLabel("From", { exact: true }).inputValue(), "the person");
  assert.equal(await editor.getByLabel("Recipient", { exact: true }).inputValue(), "docs");
  const message = editor.getByLabel("Message", { exact: true });
  assert(await message.evaluate((node) => node === document.activeElement));
  await message.fill("Yes, ship it.");
  await editor.getByRole("button", { name: "Send message", exact: true }).click();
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
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
  await board.getByRole("button", { name: "Refresh board", exact: true }).click();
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
