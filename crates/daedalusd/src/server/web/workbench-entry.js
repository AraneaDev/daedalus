import { captureBoardVisit, leaveAgentBoard, showAgentBoard, startAgentBoard } from "./workbench-agent-board.js";
import * as plans from "./workbench-agent-plans.js";
import { startBrowserPreferences } from "./workbench-browser-preferences.js";
import * as clipboard from "./workbench-client-local.js";
import * as coordination from "./workbench-coordination.js";
import * as settings from "./workbench-settings.js";
import * as setup from "./workbench-setup.js";
import { startSplitLayout } from "./workbench-split-layout.js";
import { scheduleResize, setTheme, startWorkbench } from "./workbench.js";

startBrowserPreferences({ setTheme, scheduleResize });

// Connect feature callbacks before any polling begins.
startSplitLayout({ cachedSettingsState: settings.cachedSettingsState, recordSettings: settings.recordSettings });
settings.startSettings({
  clearSharingReview: coordination.clearSharingReview,
  showSharing: coordination.showSharing,
  resetStatusEditor: coordination.resetStatusEditor,
  showAgentBoard,
});
startAgentBoard(plans);
clipboard.startLocalClient();
startWorkbench({ board: { captureBoardVisit, leaveAgentBoard }, clipboard, coordination, settings, setup });
