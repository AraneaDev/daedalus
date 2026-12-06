// The workspace's widget result cache: the latest result per widget, when it was read, and the
// read ordering that lets a newer read win. Every write to the cache goes through this module.
let widgetResultCache;
let session;
let cachedSettingsState;

// Injected by workbench-entry.js: settings imports this module, so it cannot import settings.
function startWidgetResults(workbenchSession, settingsState) {
  session = workbenchSession;
  cachedSettingsState = settingsState;
}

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
// Stores a read's snapshots. Returns false, changing nothing, when the read is stale.
function storeWidgetResults(read, snapshots, replace) {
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
  return true;
}
function forgetWidgetResults(ids) {
  const { results, orders, readAt } = currentWidgetResultCache();
  for (const id of ids) {
    results.delete(id);
    orders.delete(id);
    readAt.delete(id);
  }
}
function manualWidgetRead() {
  return currentWidgetResultCache().manual;
}
function startManualWidgetRead(read) {
  read.cache.manual = read;
}
// Ends a manual refresh if it is still the pending one. Returns whether it was.
function endManualWidgetRead(read) {
  if (read.cache.manual !== read) return false;
  read.cache.manual = null;
  return true;
}
function resetWidgetResults() {
  widgetResultCache = null;
}

export {
  beginWidgetResultRead, currentWidgetResultCache, endManualWidgetRead, forgetWidgetResults, manualWidgetRead,
  resetWidgetResults, startManualWidgetRead, startWidgetResults, storeWidgetResults,
};
