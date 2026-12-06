import {
  browserSettings, cachedSettingsState, currentWidgetSettingsView, isCurrentSettingsView, loadSettingsState,
  recordSettings, renderWidgetSettings, sharedStates, syncPaneWidgetActions, syncSettingsBoardShortcut,
  syncWidgetEditorTemplates, widgetSurfaces,
} from "./workbench-settings.js";
import { clearSplitPaneCache, renderSplitLayout } from "./workbench-split-layout.js";
import { refreshLibrary, renderLibrary } from "./workbench-template-library-ui.js";
import { createPaneFooter } from "./workbench-pane-footer.js";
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

let widgetResultCache;
let surfaceRequest = 0;
let surfaceWorkspace = null;
let surfaceWorkspaceGeneration = -1;
let surfaceLastRead = 0;

function currentWidgetResultCache() {
  if (widgetResultCache?.workspace !== session.workspaceId || widgetResultCache?.generation !== session.workspaceGeneration) {
    widgetResultCache = {
      workspace: session.workspaceId, generation: session.workspaceGeneration, results: new Map(), orders: new Map(),
      readAt: new Map(), sequence: 0, manual: null,
    };
  }
  return widgetResultCache;
}
function beginWidgetResultRead(workspace, state, target = null) {
  const cache = currentWidgetResultCache();
  if (cache.workspace !== workspace || cachedSettingsState(workspace)?.revision !== state.revision) return null;
  return { cache, revision: state.revision, ids: state.document.widgets.map(({ id }) => id), order: ++cache.sequence, target };
}
function adoptWidgetResults(read, snapshots, replace) {
  const { cache, revision, ids, order } = read;
  if (cache !== currentWidgetResultCache() || cachedSettingsState(cache.workspace)?.revision !== revision) return false;
  if (snapshots.some(({ workbench_revision: origin }) => origin != null && origin !== revision)) return false;
  const incoming = new Map(snapshots.map(({ id, result }) => [id, result]));
  for (const id of ids) {
    const forced = cache.manual === read && read.target === id;
    if (!forced && cache.manual?.target === id && cache.manual.revision === revision) continue;
    if (order <= (cache.orders.get(id) ?? 0) || (!replace && !incoming.has(id))) continue;
    if (incoming.has(id)) {
      cache.results.set(id, incoming.get(id));
      cache.readAt.set(id, new Date().toISOString().slice(11, 19) + " UTC");
    } else {
      cache.results.delete(id);
      cache.readAt.delete(id);
    }
    // Reads started while this forced refresh was pending may have sampled
    // the previous value. A later read may supersede the manual result.
    cache.orders.set(id, forced ? cache.sequence : order);
  }
  renderWorkspaceSurfaces();
  if (currentWidgetSettingsView()) renderWidgetSettings();
  if (read.target !== null && !incoming.has(read.target)) {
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
    sharedStates.clear();
    widgetResultCache = null;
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

export {
  adoptWidgetResults, beginWidgetResultRead, currentWidgetResultCache, readWidgetResults, refreshWorkspaceSurface,
  renderWorkspaceSurfaces,
};
