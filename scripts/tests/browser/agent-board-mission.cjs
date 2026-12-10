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
