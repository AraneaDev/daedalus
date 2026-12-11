// The result drawer: opened from a result in the Conversation feed or in Done. It shows the
// outcome, the task's goal, who reported it, the brief and the result.
import { FOLLOW_UP_TASK, resultOwner, taskPill } from "./workbench-agent-board-copy.js";
import { boardRegionFocus, isCurrentBoard, openDrawer } from "./workbench-agent-board.js";
import { focusDrawerClose, registerDrawer } from "./workbench-agent-drawer.js";
import { openDispatch } from "./workbench-agent-operations.js";
import { boardBrief, updateBoardPanel } from "./workbench-agent-tasks.js";
import { outcomeOf } from "./workbench-agent-work.js";
import { button, byId, element } from "./workbench-ui.js";

function openResultDetails(view, sequence) {
  if (!isCurrentBoard(view) || view.operation || !view.timelineResults.has(sequence)) return;
  // Closing returns to the Done card when that is where the result was opened.
  view.resultFromWork = byId("board-columns").contains(document.activeElement);
  openDrawer(view, "result");
  view.resultDetail = sequence;
  renderResultDetails(view);
  byId("board-drawer-body").scrollTop = 0;
  focusDrawerClose();
}

function closeResultDetails(view, focus = true) {
  if (view.resultDetail === null) return;
  const sequence = view.resultDetail;
  view.resultDetail = null;
  renderResultDetails(view);
  if (focus) {
    // Only a row that is rendered and shown takes focus: Done holds its newest results and the
    // feed follows its filters, so the result may be in neither.
    const shown = (node) => node?.isConnected && node.getClientRects().length > 0 ? node : null;
    const card = view.resultFromWork &&
      shown(byId("board-columns").querySelector(`[data-focus-group="result-${sequence}"] button`));
    const result = shown([...byId("board-feed").querySelectorAll("[data-result-sequence]")]
      .find((button) => button.dataset.resultSequence === String(sequence)));
    (card || result || boardRegionFocus())?.focus();
  }
}

function markSelectedResult(view) {
  for (const control of byId("board-feed").querySelectorAll("[data-result-sequence]")) {
    if (control.dataset.resultSequence === String(view.resultDetail)) control.setAttribute("aria-current", "true");
    else control.removeAttribute("aria-current");
  }
}

// The result drawer: the outcome's pill, the task's goal, who reported it, the brief and the
// result, with "Follow-up task" in the footer. The browser mirror of the native `result_rows`.
function resultDrawer(view) {
  const result = view.timelineResults.get(view.resultDetail);
  if (!result) {
    return { label: "Result details", pill: null, title: "Result details", actions: null, footer: null,
      content: { signature: "gone", render: () => [element("p", "This result is no longer available.")] } };
  }
  const { event, brief } = result;
  const outcome = outcomeOf(event.outcome);
  return {
    label: "Result details",
    pill: taskPill.forOutcome(outcome),
    title: brief?.goal ?? "Result details",
    actions: null,
    content: {
      signature: [view.resultDetail, result],
      render: () => {
        const owner = element("h3", resultOwner(outcome, event.name));
        owner.className = "board-drawer-section";
        const text = element("p", event.result);
        text.className = "board-result";
        return [owner, brief ? boardBrief(brief, { includeGoal: true, inspector: true }) : element("p", "Task " + event.task), text];
      },
    },
    footer: {
      signature: view.resultDetail,
      render: () => {
        const followUp = button(FOLLOW_UP_TASK, () => {
          const selected = view.timelineResults.get(event.sequence);
          if (isCurrentBoard(view) && !view.operation && view.resultDetail === event.sequence && selected) {
            openDispatch(view, selected.brief, selected.event.result);
          }
        }, "agent.dispatch", "forward");
        followUp.classList.add("primary");
        return [followUp];
      },
    },
  };
}
registerDrawer("result", resultDrawer);

function renderResultDetails(view) {
  markSelectedResult(view);
  updateBoardPanel();
}

export { closeResultDetails, openResultDetails, renderResultDetails };
