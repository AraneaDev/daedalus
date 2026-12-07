import {
  browserSettings, cachedSettingsState, currentWidgetSettingsView, forgetSettingsCache, isCurrentSettingsView,
  loadSettingsState, recordSettings, renderWidgetSettings, syncPaneWidgetActions, syncSettingsBoardShortcut,
  syncWidgetEditorTemplates, widgetSurfaces,
} from "./workbench-settings.js";
import { clearSplitPaneCache, renderSplitLayout } from "./workbench-split-layout.js";
import { refreshLibrary, renderLibrary } from "./workbench-template-library-ui.js";
import { createPaneFooter } from "./workbench-pane-footer.js";
import {
  beginWidgetResultRead, currentWidgetResultCache, resetWidgetResults, storeWidgetResults,
} from "./workbench-widget-results.js";
import { renderWidgetStatus } from "./workbench-widget-surfaces.js";
import { syncLibraryConnection } from "./workbench-widget-template-library.js";
import {
  actionRpc, announce, captureTerminalNavigation, currentTerminalGrid, dialogs, invalidateTerminalNavigation,
  labeledPanes, paneSessionName, paneSummary, refreshWorkspace, roleLabels, session, setPane, terminalSize,
} from "./workbench.js";

const paneFooter = createPaneFooter({
  actionRpc, announce, captureTerminalNavigation, dialogs, invalidateTerminalNavigation, labeledPanes,
  paneSessionName, paneSummary, refreshWorkspace, renderWidgetStatus, roleLabels, session, setPane, terminalSize,
});

let surfaceRequest = 0;
let surfaceWorkspace = null;
let surfaceWorkspaceGeneration = -1;
let surfaceLastRead = 0;

function adoptWidgetResults(read, snapshots, replace) {
  if (!storeWidgetResults(read, snapshots, replace)) return false;
  renderWorkspaceSurfaces();
  if (currentWidgetSettingsView()) renderWidgetSettings();
  if (read.target !== null && !snapshots.some(({ id }) => id === read.target)) {
    throw new Error("The widget returned no result. Refresh again to retry.");
  }
  return true;
}
async function readWidgetResults(workspace, state) {
  const read = beginWidgetResultRead(workspace, state);
  if (!read) return false;
  const results = await actionRpc("widget.results", { workspace_id: workspace }, "WidgetResults");
  return adoptWidgetResults(read, results, true);
}

async function refreshWorkspaceSurface(workspace, force = false) {
  const now = Date.now();
  const selection = session.workspaceGeneration;
  const switched = workspace !== surfaceWorkspace || selection !== surfaceWorkspaceGeneration;
  if (switched) {
    surfaceWorkspace = workspace;
    surfaceWorkspaceGeneration = selection;
    surfaceLastRead = 0;
    renderWorkspaceSurfaces();
  }
  if (!workspace || !(force || switched || now - surfaceLastRead > 12000)) return;
  const generation = ++surfaceRequest;
  surfaceLastRead = now;
  try {
    const state = await loadSettingsState(workspace);
    if (generation !== surfaceRequest || workspace !== session.workspaceId || selection !== session.workspaceGeneration) return;
    recordSettings(workspace, state);
    const reviewed = cachedSettingsState(workspace);
    if (reviewed.document.widgets.length) await readWidgetResults(workspace, reviewed);
  } catch {
    // The workbench still provides terminal controls while optional panels reconnect.
  }
}
document.addEventListener("workbench:workspace", ({ detail }) => {
  renderPaneWidgetSummary();
  syncPaneWidgetActions();
  syncSettingsBoardShortcut();
  void refreshWorkspaceSurface(detail?.id ?? null);
});
document.addEventListener("workbench:events", ({ detail }) => {
  if (syncLibraryConnection()) {
    syncWidgetEditorTemplates();
    if (browserSettings.section === "templates" && browserSettings.view && isCurrentSettingsView(browserSettings.view)) {
      renderLibrary();
      void refreshLibrary();
    }
  }
  if (detail.gap) {
    forgetSettingsCache();
    resetWidgetResults();
    clearSplitPaneCache();
  }
  if (session.workspaceId && (detail.gap || detail.events.some(({ workspace_id: workspace, action }) => workspace === session.workspaceId &&
      /^(settings\.|widget\.|sharing\.|setup\.save_and_launch)/.test(action)))) {
    void refreshWorkspaceSurface(session.workspaceId, true);
  }
});
document.addEventListener("workbench:pane", () => {
  renderSplitLayout();
  renderPaneWidgetSummary();
});
document.addEventListener("workbench:grid", renderPaneWidgetSummary);

function renderWorkspaceSurfaces() {
  renderSplitLayout();
  const state = cachedSettingsState(session.workspaceId);
  paneFooter.renderCargoShortcuts(session.activeWorkspace, state?.document.pane_widgets ?? {});
  widgetSurfaces.renderPinnedWidgets(session.workspaceId, state, currentWidgetResultCache().results);
  renderPaneWidgetSummary();
}

function renderPaneWidgetSummary() {
  const grid = currentTerminalGrid();
  paneFooter.renderPaneSummary({
    workspace: session.activeWorkspace,
    config: cachedSettingsState(session.workspaceId)?.document.pane_widgets ?? {},
    pane: paneSummary(),
    insight: grid?.pane_id === session.paneId ? grid.insight : null,
  });
}

export { adoptWidgetResults, readWidgetResults, refreshWorkspaceSurface, renderWorkspaceSurfaces };
