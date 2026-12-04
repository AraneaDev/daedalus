import { captureBoardVisit, leaveAgentBoard, showAgentBoard, startAgentBoard } from "./workbench-agent-board.js";
import * as plans from "./workbench-agent-plans.js";
import * as clipboard from "./workbench-client-local.js";
import { startConnection } from "./workbench-connection.js";
import * as coordination from "./workbench-coordination.js";
import * as settings from "./workbench-settings.js";
import * as setup from "./workbench-setup.js";
import { startSplitLayout } from "./workbench-split-layout.js";
import { reconcileWorkspace, refreshEvents, refreshWorktreesAfterReconnect, startWorkbench } from "./workbench.js";

// Connect feature callbacks before any polling begins.
startConnection({
  refreshEvents, reconcileWorkspace,
  onReconnect() {
    setup.refreshRecentProjectsAfterReconnect();
    refreshWorktreesAfterReconnect();
  },
});
startSplitLayout({ cachedSettingsState: settings.cachedSettingsState, recordSettings: settings.recordSettings });
settings.startSettings({
  clearSharingReview: coordination.clearSharingReview,
  resetStatusEditor: coordination.resetStatusEditor,
  showAgentBoard,
});
startAgentBoard(plans);
clipboard.startLocalClient();
startWorkbench({ board: { captureBoardVisit, leaveAgentBoard }, clipboard, coordination, settings, setup });
