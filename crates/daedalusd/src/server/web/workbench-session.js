// Browser workbench session state. workbench.js owns the writes; other modules
// read the current values through the getters, so a read always sees the
// latest value instead of a copy taken before an await.
export function createSession({ token = null, workspaceId = null } = {}) {
  const state = {
    actionEvents: [],
    activeWorkspace: null,
    daemonEpoch: null,
    eventCursor: null,
    paneId: null,
    token,
    workspaceGeneration: 0,
    workspaceId,
  };
  return {
    get actionEvents() { return state.actionEvents; },
    get activeWorkspace() { return state.activeWorkspace; },
    get daemonEpoch() { return state.daemonEpoch; },
    get eventCursor() { return state.eventCursor; },
    get paneId() { return state.paneId; },
    get token() { return state.token; },
    get workspaceGeneration() { return state.workspaceGeneration; },
    get workspaceId() { return state.workspaceId; },
    // A user switch starts a new generation and forgets the previous workspace.
    switchWorkspace(id) {
      state.workspaceGeneration++;
      state.workspaceId = id;
      state.activeWorkspace = null;
    },
    // A read that settles on another workspace keeps the current generation.
    selectWorkspaceId(id) {
      state.workspaceId = id;
    },
    publishWorkspace(workspace) {
      state.activeWorkspace = workspace;
    },
    selectPane(id) {
      state.paneId = id;
    },
    observeDaemonEpoch(epoch) {
      state.daemonEpoch = epoch;
    },
    recordEvents(page) {
      state.eventCursor = page.cursor;
      state.actionEvents = [...(page.gap ? [] : state.actionEvents), ...page.events].slice(-256);
    },
  };
}
