// Evaluated first, settings and its surfaces before sharing before status before journal, to keep their
// top-level listener order.
import * as workspaceSurfaces from "./workbench-workspace-surfaces.js";
import "./workbench-recovery.js";
import "./workbench-automation.js";
import * as templateLibrary from "./workbench-template-library-ui.js";
import { clearSharingReview, showSharing } from "./workbench-sharing.js";
import { resetStatusEditor } from "./workbench-status-editor.js";
import { syncWorkspaceRecap } from "./workbench-journal.js";
import {
  eligibleAgentPanes, fillSelect, paneOptions, resetAgentPicker, updateAgentPicker,
} from "./workbench-agent-picker.js";
import { captureBoardVisit, leaveAgentBoard, showAgentBoard, startAgentBoard } from "./workbench-agent-board.js";
import * as tasks from "./workbench-agent-tasks.js";
import { jumpAgent, openInbox } from "./workbench-inbox.js";
import * as attention from "./workbench-agent-attention.js";
import * as drawer from "./workbench-agent-drawer.js";
import * as operations from "./workbench-agent-operations.js";
import * as conversation from "./workbench-agent-conversation.js";
import * as plans from "./workbench-agent-plans.js";
import * as team from "./workbench-agent-team-column.js";
import * as work from "./workbench-agent-work.js";
import * as addTerminal from "./workbench-agent-add-terminal.js";
import { startTeamRequests } from "./workbench-agent-team-requests.js";
import * as teams from "./workbench-agent-team.js";
import * as firstRun from "./workbench-agent-first-run.js";
import { startBrowserPreferences } from "./workbench-browser-preferences.js";
import * as clipboard from "./workbench-client-local.js";
import * as settings from "./workbench-settings.js";
import * as setup from "./workbench-setup.js";
import { askWorkspace } from "./workbench-recent-projects.js";
import { startSplitLayout, taskShellSize } from "./workbench-split-layout.js";
import { startWidgetResults } from "./workbench-widget-results.js";
import { execute, paneSummary, scheduleResize, session, setTheme, startWorkbench } from "./workbench.js";

const coordination = {
  eligibleAgentPanes, fillSelect, paneOptions, resetAgentPicker, syncWorkspaceRecap, updateAgentPicker,
};

startBrowserPreferences({ setTheme, scheduleResize });

// Connect feature callbacks before any polling begins.
startWidgetResults(session, settings.cachedSettingsState);
startSplitLayout({ cachedSettingsState: settings.cachedSettingsState, recordSettings: settings.recordSettings });
settings.startSettings({
  clearSharingReview,
  showSharing,
  resetStatusEditor,
  showAgentBoard,
}, workspaceSurfaces, templateLibrary);
startTeamRequests(execute);
startAgentBoard(plans, operations, conversation, drawer, tasks, attention, team, work, addTerminal, teams, firstRun);
tasks.startAgentTasks(operations, { paneSummary }, attention);
attention.startAgentAttention(plans, operations, conversation);
drawer.startAgentDrawer(conversation, {
  openReconnect: operations.openReconnect,
  removalBlocker: team.removalBlocker,
  renderTeamColumn: team.renderTeamColumn,
  updateBoardPanel: tasks.updateBoardPanel,
});
teams.startAgentTeam(attention.forgetRequest);
team.startTeamColumn(operations, drawer, addTerminal);
operations.startAgentOperations(plans, conversation, attention.focusAttention);
clipboard.startLocalClient();
startWorkbench({ jumpAgent, openInbox, taskShellSize, board: { captureBoardVisit, leaveAgentBoard, teamCommands: teams.teamCommands }, clipboard, coordination, settings,
  setup: { ...setup, askWorkspace } });
