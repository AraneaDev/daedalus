import { workspaceCache } from "./workbench-session.js";
import { peekTarget } from "./workbench-terminal-links.js";
import { personal } from "./workbench-personalization.js";
import { button, byId, cycleNavigation, on, reorderControls, storageGet } from "./workbench-ui.js";

// Titles come from compact pane metadata. Never use terminal output or command arguments.
const workspaceKey = (id) => "daedalus.browser.workspace-title." + id;
const taskKey = (ws, id) => "daedalus.browser.task-title." + ws + "." + id;
function working(pane) {
  return pane.status === "busy" || (pane.status === "idle" &&
    (pane.program_status?.state === "working" || pane.tab_activity?.working_frame));
}
export function activityTitle(pane, root, base) {
  if (!working(pane)) return base;
  const folder = pane.cwd !== root && pane.cwd?.split(/[\\/]/).filter(Boolean).at(-1);
  if (!folder || /[\p{Cc}\p{Cf}]/u.test(folder)) return base;
  return base + " · " + [...folder].slice(0, 40).join("");
}
function liveTitle(workspace, fallback, members) {
  const pane = workspace.panes.find((pane) => (!members || members.includes(pane.id)) && working(pane));
  if (!pane) return fallback;
  const role = { agent: "Agent", service: "Service", runner: "Runner" }[pane.role];
  return activityTitle(pane, workspace.root_dir, pane.session_name?.trim() || role) + " · Running";
}
export function workspaceTitle(workspace) {
  const saved = storageGet(localStorage, workspaceKey(workspace.id));
  return saved === "" ? liveTitle(workspace, workspace.name) : saved ?? workspace.name;
}

// A removed or hidden leaf promotes its sibling, keeping the sibling's own ratio.
function mapTree(node, visit, path) {
  if (!node) return null;
  if (node.leaf) return visit(node.leaf);
  const first = mapTree(node.split.first, visit, path === undefined ? undefined : path + "0");
  const second = mapTree(node.split.second, visit, path === undefined ? undefined : path + "1");
  if (path !== undefined && first && second) return { split: { ...node.split, first, second, path } };
  return first && second ? { split: { ...node.split, first, second } } : first ?? second;
}

function flatTree(tab) {
  const axis = tab.vertical ? "vertical" : "horizontal";
  function balanced(ids) {
    if (ids.length === 1) return { leaf: ids[0] };
    const middle = Math.ceil(ids.length / 2);
    return { split: { axis, ratio: Math.round(100 * middle / ids.length),
      first: balanced(ids.slice(0, middle)), second: balanced(ids.slice(middle)) } };
  }
  return { split: { axis, ratio: tab.ratio, first: { leaf: tab.panes[0] }, second: balanced(tab.panes.slice(1)) } };
}

function project(tab, trees, node) {
  if (!node?.split) {
    delete trees[tab.id];
    return;
  }
  trees[tab.id] = node;
  tab.vertical = node.split.axis === "vertical";
  tab.ratio = node.split.ratio;
  tab.panes = [];
  mapTree(node, (leaf) => { tab.panes.push(leaf); return { leaf }; });
}

// Only the daemon's revisioned document crosses viewers. The selected pane per
// tab and zoom stay with this viewer, even when a remote edit reorders panes.
export function createTerminalTasks({
  session, request, execute, actionRpc, refreshWorkspace, announce, labeledPanes, render, redrawRail, setPane,
  showDialog, inDialog, focusTerminalCapture, captureTerminalNavigation,
}) {
  const organizer = byId("terminal-organizer");
  const list = byId("task-panes");
  const preview = byId("task-preview");
  const bar = byId("terminal-tasks");
  const tabs = byId("task-tabs");
  const overflow = byId("task-overflow");
  function resizeTabs() {
    if (bar.hidden) return;
    // Measure against the space available without the chooser to avoid oscillation.
    const extra = overflow.hidden ? 0 : overflow.offsetWidth + (parseFloat(getComputedStyle(bar).gap) || 0);
    overflow.hidden = tabs.scrollWidth <= tabs.clientWidth + extra;
  }
  new ResizeObserver(resizeTabs).observe(tabs);
  overflow.addEventListener("change", () => choose(overflow.value));
  reorderControls(tabs, {
    vertical: false,
    group: () => layout() && { base: layout(), ids: layout().tabs.map((tab) => tab.id) },
    move: async ({ base }, ids) => {
      try {
        await save(base, (tasks) => {
          const byId = new Map(tasks.tabs.map((tab) => [tab.id, tab]));
          tasks.tabs = ids.map((key) => byId.get(key));
        });
      } catch (error) { announce(error.message, true); }
    },
  });
  // Watches belong to this page and daemon, across workspace switches.
  const watches = workspaceCache();
  let watchEpoch;
  let view;
  let catalog;
  let reviewed;
  let peekSequence = 0;

  const workspace = () => session.activeWorkspace;
  const current = (v) => v && v === view && v.id === session.workspaceId &&
    v.generation === session.workspaceGeneration && v.epoch === session.daemonEpoch;
  const layout = () => current(view) ? view.tasks : null;
  const active = () => layout()?.tabs.find((tab) => tab.id === view.tab);
  const owner = (id) => layout()?.tabs.find((tab) => tab.panes.includes(id))?.id ?? "";
  const parked = (id) => layout()?.parked.includes(id);
  const live = (id) => workspace()?.panes.some((pane) => pane.id === id);

  function projectPane(id) {
    const pair = view?.temporary;
    if (!pair) return id;
    return id === pair.from ? pair.to : id === pair.to ? pair.from : id;
  }
  function placement(pane) {
    if (!view?.temporary) return pane;
    return workspace().panes.find(({ id }) => id === projectPane(pane.id)) ?? pane;
  }
  function watchAgents() {
    return new Map(workspace().panes.filter((pane) => pane.role === "agent" && typeof pane.status === "string" &&
      pane.status !== "exited" && !parked(pane.id) && owner(pane.id) === view.tab &&
      (view.tab || pane.id === session.paneId)).map((pane) => [pane.id, pane.tab_activity?.attention_seq ?? 0]));
  }
  function wakeTabs() {
    if (!layout()) return;
    for (const [key, agents] of view.hidden) {
      for (const [id, seq] of agents) {
        const pane = workspace().panes.find((pane) => pane.id === id);
        if (!pane || parked(id) || (owner(id) || id) !== key) agents.delete(id);
        else if (pane.tab_activity?.attention_seq > seq) {
          view.hidden.delete(key);
          break;
        }
      }
      if (!agents.size) view.hidden.delete(key);
    }
    const pair = view.temporary;
    if (pair && (!live(pair.from) || !live(pair.to) || parked(pair.from) || parked(pair.to) || owner(pair.from) !== view.tab)) {
      view.temporary = null;
      if (live(session.paneId) && !parked(session.paneId)) follow(session.paneId);
      announce("Temporary view ended because the terminals changed.");
    }
  }

  function read(v) {
    return execute(v.nested ? "terminal.task_trees" : "terminal.tasks", { workspace_id: v.id });
  }
  function tree() {
    return layout() && view.trees?.[view.tab];
  }
  function reset() {
    if (organizer.open) organizer.close();
    bar.hidden = true;
    if (watchEpoch !== session.daemonEpoch) {
      watchEpoch = session.daemonEpoch;
      watches.clear();
    }
    const hidden = watches.getOrCreate(session.workspaceId, () => new Map());
    view = { hidden, id: session.workspaceId, generation: session.workspaceGeneration, epoch: session.daemonEpoch,
      tab: "", focus: new Map(), zoom: new Set(), lastRead: 0 };
  }
  document.addEventListener("workbench:workspace-pending", reset);

  // Read membership before selecting an initial PTY. A parked pane must not
  // receive keyboard focus, a resize or even a snapshot on a fresh page.
  async function prepare(workspace) {
    if (!current(view)) reset();
    const v = view;
    if (!workspace || v.legacy) return;
    const membership = workspace.panes.map(({ id }) => id).join();
    if (v.tasks) {
      // Recovery replaces parked IDs. Check new panes before publishing the
      // workspace, since even a temporary fallback selection polls a terminal.
      if (workspace.panes.some(({ id }) => !live(id))) {
        const tasks = await read(v);
        if (!current(v)) return;
        publish(v, tasks, workspace);
        v.membership = membership;
        v.lastRead = Date.now();
      }
      return;
    }
    v.membership = membership;
    v.preparing ??= refresh(true).finally(() => { v.preparing = null; });
    await v.preparing;
    if (current(v) && !v.tasks && !v.legacy) {
      throw new Error("Cannot check parked terminals. Refresh to retry.");
    }
  }

  function observe() {
    if (!current(view)) reset();
    if (!workspace()) return;
    wakeTabs();
    const membership = workspace().panes.map(({ id }) => id).join();
    if (view.membership !== membership || Date.now() - view.lastRead > 12000) {
      view.membership = membership;
      void refresh();
    }
  }

  function capabilities(epoch) {
    if (!catalog || catalog.epoch !== epoch) {
      catalog = { epoch, promise: request("/api/v2/actions") };
    }
    return catalog.promise;
  }

  function features(actions) {
    const has = (key) => actions.some(({ id, available }) => id === key && available !== false);
    return {
      placement: has("terminal.place_pane"),
      transfer: has("terminal.move_pane"),
      records: has("terminal.records") && has("terminal.save_records"),
      nested: has("terminal.task_trees") && has("terminal.save_task_trees"),
      image: has("terminal.paste_image"),
      commit: has("changes.commit_all"),
      changes: has("changes.list") && has("changes.diff"),
      files: has("files.list") && has("files.preview"),
    };
  }

  // Check a destination without switching the active task view. The inbox
  // revalidates navigation and connection before installing this exact read.
  async function forSelection(id) {
    const epoch = session.daemonEpoch;
    try {
      const { actions } = await capabilities(epoch);
      const supported = features(actions);
      if (!actions.some(({ id }) => id === "terminal.tasks")) return { legacy: true, ...supported };
      const result = await read({ id, ...supported });
      const tasks = supported.nested ? result.tasks : result;
      const newer = session.workspaceId === id && layout()?.revision > tasks.revision;
      return { tasks: newer ? layout() : tasks, trees: newer ? view.trees : result.trees, ...supported };
    } catch (error) {
      if (catalog?.epoch === epoch) catalog = null;
      throw error;
    }
  }

  function installSelection(workspace, prepared) {
    if (!current(view)) reset();
    Object.assign(view, prepared, { membership: workspace.panes.map(({ id }) => id).join(),
      lastRead: Date.now(), initial: false });
  }

  async function refresh(initial = false) {
    const v = view;
    if (!current(v) || !v.id || v.membership === undefined) return;
    v.lastRead = Date.now();
    if (v.reading) { v.again = true; return; }
    v.reading = true;
    try {
      const { actions } = await capabilities(v.epoch);
      if (!current(v)) return;
      Object.assign(v, features(actions));
      if (!actions.some(({ id }) => id === "terminal.tasks")) {
        v.legacy = true;
        return;
      }
      const tasks = await read(v);
      if (initial && current(v)) {
        v.tasks = v.nested ? tasks.tasks : tasks;
        v.trees = tasks.trees;
        v.initial = true;
        if (session.paneId && !parked(session.paneId)) follow(session.paneId);
      } else if (current(v)) {
        const next = v.nested ? tasks.tasks : tasks;
        const focus = projectPane(session.paneId);
        // A removed leaf can mean either unassignment or a move to another
        // workspace. Resolve membership before following it out of its tab.
        if (v.tasks && next.revision > v.tasks.revision && owner(focus) &&
            !next.tabs.some((tab) => tab.panes.includes(focus))) {
          if (!await refreshWorkspace(true)) return;
        }
        publish(v, tasks);
      }
    } catch (error) {
      if (current(v)) {
        catalog = null;
        if (v.tasks) announce(error.message, true);
      }
    } finally {
      v.reading = false;
      if (current(v) && v.again) { v.again = false; void refresh(); }
    }
  }
  document.addEventListener("workbench:events", ({ detail }) => {
    if (detail.gap || detail.events.some((event) =>
      event.workspace_id === session.workspaceId && ["terminal.save_tasks", "terminal.save_task_trees", "terminal.move_pane", "terminal.place_pane"].includes(event.action))) void refresh();
  });
  document.addEventListener("workbench:view", () => void refresh());

  function publish(v, result, membership = workspace()) {
    const tasks = v.nested ? result.tasks : result;
    if (!current(v) || (v.tasks && tasks.revision <= v.tasks.revision)) return;
    v.tasks = tasks;
    v.trees = result.trees;
    if (!active()) v.tab = "";
    if (membership?.panes.some(({ id }) => id === session.paneId) && !parked(session.paneId)) follow(session.paneId);
    const lostFocus = parked(session.paneId) && document.activeElement === byId("terminal-capture");
    // render switches panes and retires the IME range before moving focus.
    render();
    if (lostFocus) byId("organize-terminals").focus({ preventScroll: true });
  }

  function applyView({ workspace_id, pane_id, revision, zoom }) {
    const tasks = layout();
    if (!tasks || workspace_id !== session.workspaceId ||
        tasks.revision !== revision || view.temporary || parked(pane_id) || !owner(pane_id) ||
        !workspace()?.panes.some((pane) => pane.id === pane_id && typeof pane.status === "string") ||
        document.querySelector("dialog[open]")) return false;
    setPane(pane_id, { persist: false });
    if (session.paneId !== pane_id) return false;
    if (zoom === true) view.zoom.add(view.tab);
    if (zoom === false) view.zoom.delete(view.tab);
    render();
    focusTerminalCapture();
    return true;
  }

  function follow(id) {
    if (!layout() || !id) return;
    if (view.temporary && owner(projectPane(id)) !== view.tab) view.temporary = null;
    view.tab = owner(projectPane(id));
    view.hidden.delete(view.tab || id);
    view.focus.set(view.tab, projectPane(id));
    drawTabs();
  }
  function visible(entries) {
    if (!layout()) return entries;
    const task = active();
    const available = entries.filter(([pane]) => !parked(pane.id) && !view.hidden.has(pane.id) && owner(projectPane(pane.id)) === view.tab);
    if (task) available.sort(([a], [b]) => task.panes.indexOf(projectPane(a.id)) - task.panes.indexOf(projectPane(b.id)));
    return available;
  }
  function fallback(preferred) {
    if (!layout()) return preferred;
    if (view.initial) {
      view.initial = false;
      const target = preferred && !parked(preferred) && !view.hidden.has(owner(preferred) || preferred) ? preferred :
        workspace().panes.find(({ id }) => !parked(id) && !view.hidden.has(owner(id) || id))?.id;
      if (target) view.tab = owner(target);
    }
    const entries = visible(labeledPanes(workspace().panes));
    const remembered = view.focus.get(view.tab) ?? preferred;
    return entries.find(([pane]) => pane.id === remembered)?.[0].id ?? entries[0]?.[0].id ?? null;
  }
  function choose(id) {
    view.temporary = null;
    view.hidden.delete(id);
    view.initial = false;
    view.tab = id;
    setPane(fallback(null));
    render();
    void refresh();
  }
  function taskTitle(task) {
    const saved = storageGet(localStorage, taskKey(view.id, task.id));
    return saved === task.name ? liveTitle(workspace(), task.name, task.panes) : task.name;
  }
  function drawTabs() {
    bar.hidden = !layout();
    if (bar.hidden) return;
    const entries = [["", "Workspace"], ...layout().tabs.filter(({ id }) => !view.hidden.has(id)).map((task) => [task.id, taskTitle(task)])];
    const signature = JSON.stringify(entries);
    if (tabs.dataset.signature !== signature) {
      tabs.dataset.signature = signature;
      overflow.replaceChildren(...entries.map(([id, name]) => new Option(name, id)));
      const focusedId = tabs.contains(document.activeElement) ? document.activeElement.dataset.id : undefined;
      tabs.replaceChildren(...entries.map(([id, name]) => {
        const node = button(name, () => choose(id));
        node.dataset.id = id;
        if (id) {
          node.draggable = true;
          node.setAttribute("aria-keyshortcuts", "Alt+Shift+ArrowLeft Alt+Shift+ArrowRight");
        }
        node.title = id ? name + " · Alt+Shift+←/→ to reorder" : name;
        return node;
      }));
      if (focusedId !== undefined) {
        [...tabs.children].find((node) => node.dataset.id === focusedId)?.focus();
      }
    }
    overflow.value = view.tab;
    resizeTabs();
    for (const node of tabs.children) {
      if (node.dataset.id === view.tab) {
        if (!node.hasAttribute("aria-current")) {
          node.setAttribute("aria-current", "page");
          node.scrollIntoView({ block: "nearest", inline: "nearest" });
        }
      }
      else node.removeAttribute("aria-current");
    }
  }
  on("task-tabs", "keydown", (event) => cycleNavigation(event, "task-tabs", view.tab, choose));

  async function save(base, edit, reveal) {
    if (!base || base !== layout()) throw new Error("Terminal tasks changed. Reopen Organize to review them.");
    const v = view;
    const tasks = structuredClone(base);
    const trees = structuredClone(v.trees ?? {});
    edit(tasks, trees);
    for (const tab of tasks.tabs) {
      const root = trees[tab.id]?.split;
      if (!root) continue;
      root.ratio = tab.ratio;
      root.axis = tab.vertical ? "vertical" : "horizontal";
      let index = 0;
      trees[tab.id] = mapTree(trees[tab.id], () => ({ leaf: tab.panes[index++] }));
    }
    try {
      const result = v.nested
        ? await execute("terminal.save_task_trees", { workspace_id: v.id, layout: { tasks, trees } })
        : await execute("terminal.save_tasks", { workspace_id: v.id, tasks });
      if (!current(v)) throw new Error("Workspace changed.");
      const revision = (v.nested ? result.tasks : result).revision;
      publish(v, result);
      if (reveal?.() && revision === v.tasks.revision && v.zoom.delete(v.tab)) render();
    } catch (error) {
      if (current(v)) void refresh();
      throw error;
    }
  }
  function resize(ratio) {
    const id = active().id;
    void save(layout(), (tasks) => { tasks.tabs.find((tab) => tab.id === id).ratio = ratio; })
      .catch((error) => { announce(error.message, true); render(); });
  }
  function resizeTree(base, id, path, ratio) {
    if (view.tab !== id) return;
    void save(base, (tasks, trees) => {
      let node = trees[id];
      for (const bit of path) node = node.split[bit === "0" ? "first" : "second"];
      node.split.ratio = ratio;
      if (!path) tasks.tabs.find((tab) => tab.id === id).ratio = ratio;
    }).catch((error) => { announce(error.message, true); render(); });
  }

  function visibleTree(root = tree()) {
    return mapTree(root, (leaf) => live(leaf) && !parked(leaf) ? { leaf: projectPane(leaf) } : null, "");
  }

  function renderedFlatTree() {
    // A flat task can contain more panes than the three displayed slots.
    const rendered = new Set([session.paneId]);
    for (const card of byId("split-terminals").querySelectorAll(".split-pane[data-pane]")) {
      rendered.add(card.dataset.pane);
    }
    const tab = active();
    const panes = tab.panes.filter((id) => rendered.has(projectPane(id)));
    return panes.length > 1 ? flatTree({ ...tab, panes }) : null;
  }

  function neighbor(direction) {
    const root = visibleTree(tree() ?? renderedFlatTree());
    if (!root?.split) return;
    // Match task_tree::neighbor exactly, independent of CSS gutters and rounding.
    const unit = 100n ** 16n; // One percentage per level up to MAX_DEPTH.
    const leaves = new Map();
    function visit(node, bounds) {
      if (node.leaf) return leaves.set(node.leaf, bounds);
      const { axis, ratio, first, second } = node.split;
      const i = axis === "vertical" ? 1 : 0;
      const cut = bounds[i] + (bounds[i + 2] - bounds[i]) * BigInt(ratio) / 100n;
      const a = bounds.slice();
      const b = bounds.slice();
      a[i + 2] = b[i] = cut;
      visit(first, a);
      visit(second, b);
    }
    visit(root, [0n, 0n, unit, unit]);
    const source = leaves.get(session.paneId);
    if (!source) return;
    const [near, far, across] = { Left: [0, 2, 1], Right: [2, 0, 1], Up: [1, 3, 0], Down: [3, 1, 0] }[direction];
    let best;
    let longest = 0n;
    for (const [id, bounds] of leaves) {
      if (bounds[far] !== source[near]) continue;
      const start = bounds[across] > source[across] ? bounds[across] : source[across];
      const end = bounds[across + 2] < source[across + 2] ? bounds[across + 2] : source[across + 2];
      if (end - start > longest) {
        longest = end - start;
        best = id;
      }
    }
    return best;
  }
  function swap(tab, from, to) {
    const a = tab.panes.indexOf(from);
    const b = tab.panes.indexOf(to);
    if (a < 0 || b < 0) throw new Error("Terminal tasks changed.");
    [tab.panes[a], tab.panes[b]] = [tab.panes[b], tab.panes[a]];
  }
  document.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229 || !event.shiftKey || event.altKey || event.ctrlKey === event.metaKey ||
        event.target !== byId("terminal-capture")) return;
    const command = Object.keys(personal.keys).find((key) => personal.keys[key] === event.key.toLowerCase());
    const match = /^(focus|swap)(Left|Right|Up|Down)$/.exec(command);
    if (!match) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat || !active() || byId("split-terminals").hidden) return;
    const id = neighbor(match[2]);
    if (!id || !live(id) || parked(id) || owner(projectPane(id)) !== view.tab || (view.temporary && match[1] === "swap")) return;
    if (match[1] === "focus") {
      setPane(id);
      focusTerminalCapture();
    } else {
      void save(layout(), (tasks) => swap(tasks.tabs.find((tab) => tab.id === view.tab), session.paneId, id))
        .catch((error) => announce(error.message, true));
    }
  }, { capture: true });

  function toggleZoom() {
    if (!view.zoom.delete(view.tab)) view.zoom.add(view.tab);
    render();
  }

  function resetPreview() {
    peekSequence++;
    preview.hidden = true;
    preview.textContent = "";
  }
  function updateSelection() {
    resetPreview();
    const id = list.value;
    for (const key of ["task-peek", "task-open", "task-park", "task-label", "task-rename-pane", "task-move"]) {
      byId(key).disabled = !id;
    }
    const selected = workspace().panes.find((pane) => pane.id === id);
    const shell = selected?.role === "agent" && !selected.assignment_id && typeof selected.status === "string";
    byId("task-transfer-controls").hidden = !view.transfer || !byId("task-workspace").length || !shell;
    byId("task-placement").hidden = !view.placement || !shell || Boolean(view.temporary);
    showNeighbors();
    byId("task-labels").value = reviewed?.records?.labels[id]?.join(", ") ?? "";
    byId("task-labels").disabled = byId("task-save-labels").disabled = !id;
    byId("task-copy-address").disabled = !addressFor(id);
    byId("task-label").value = layout().names[id] ?? "";
    byId("task-park").textContent = parked(id) ? "Restore" : "Park";
    byId("task-temporary").hidden = Boolean(view.temporary);
    byId("task-temporary").disabled = !id || !session.paneId || id === session.paneId || parked(id) || view.hidden.has(owner(id) || id);
    byId("task-return").hidden = !view.temporary;
    byId("task-hide").disabled = Boolean(view.temporary) || !watchAgents().size;
    byId("task-open").disabled = !id || parked(id);
    byId("task-swap").disabled = Boolean(view.temporary) || !id || !active() || owner(id) !== view.tab || parked(id) ||
      id === session.paneId || !session.paneId;
    byId("task-nesting").hidden = !view.nested;
    byId("task-flatten").disabled = !tree();
    for (const control of ["task-right", "task-below"]) byId(control).disabled = byId("task-swap").disabled;
  }
  function filter(selected = list.value || session.paneId) {
    const query = byId("task-search").value.trim().toLowerCase();
    list.replaceChildren();
    for (const [pane, name] of labeledPanes(workspace().panes)) {
      const group = layout().tabs.find((tab) => tab.id === owner(pane.id));
      const label = [group ? taskTitle(group) : "Workspace", name, ...(reviewed?.records?.labels[pane.id] ?? []), view.hidden.has(owner(pane.id) || pane.id) ? "Hidden here" : "", parked(pane.id) ? "Parked" : "", pane.id].filter(Boolean).join(" · ");
      if (label.toLowerCase().includes(query)) list.add(new Option(label, pane.id));
    }
    const finished = byId("finished-list");
    const previous = finished.value;
    finished.replaceChildren();
    for (const record of [...(reviewed?.records?.finished ?? [])].reverse()) {
      const label = [record.kept ? "Kept" : "", record.alias ?? record.role, "Exit " + (record.code ?? "unknown"),
        ...record.labels, record.pane_id].filter(Boolean).join(" · ");
      if (label.toLowerCase().includes(query)) finished.add(new Option(label, record.pane_id));
    }
    finished.value = previous;
    if (!finished.value && finished.length) finished.selectedIndex = 0;
    updateRecord();
    list.value = selected;
    if (!list.value && list.length) list.selectedIndex = 0;
    updateSelection();
  }
  function selectedRecord() {
    return reviewed?.records?.finished.find((row) => row.pane_id === byId("finished-list").value);
  }
  function updateRecord() {
    const row = selectedRecord();
    byId("task-record-labels").value = row?.labels.join(", ") ?? "";
    byId("task-record-labels").disabled = byId("task-save-record-labels").disabled = !row;
    byId("task-retain").textContent = row?.kept ? "Release record" : "Keep record";
    byId("task-retain").disabled = byId("task-forget").disabled = !row;
  }
  on("finished-list", "change", updateRecord);
  async function loadRecords(target) {
    try {
      const records = await execute("terminal.records", { workspace_id: view.id });
      if (target !== reviewed || !organizer.open) return;
      target.records = records;
      byId("terminal-records").hidden = false;
      filter();
    } catch (error) {
      if (target === reviewed && organizer.open) byId("task-status").textContent = error.message;
    }
  }
  on("task-search", "input", () => filter());
  on("task-panes", "change", updateSelection);
  on("terminal-organizer", "close", resetPreview);
  function addressFor(id) {
    if (!layout() || byId("empty-state").dataset.kind === "unavailable") return null;
    const ws = workspace();
    const pane = ws?.panes.find((pane) => pane.id === id);
    if (!pane || ws.id !== session.workspaceId || pane.workspace_id !== ws.id ||
        !["starting", "idle", "busy"].includes(pane.status)) return null;
    const address = "daedalus://peek/" + session.daemonEpoch + "/" + ws.id + "/" + id;
    return peekTarget(address) ? address : null;
  }

  on("task-copy-address", "click", async () => {
    const address = addressFor(list.value);
    const status = byId("task-status");
    if (!address) {
      status.textContent = "Terminal unavailable.";
      return;
    }
    try {
      await navigator.clipboard.writeText(address);
      status.textContent = "Copied terminal address.";
    } catch {
      status.textContent = "Clipboard unavailable.";
    }
  });

  function organize(selected) {
    if (!layout()) return;
    reviewed = { tasks: layout(), tab: view.tab, pane: session.paneId };
    for (const id of ["task-search", "task-name"]) byId(id).value = "";
    byId("task-status").textContent = "";
    const destination = byId("task-destination");
    destination.replaceChildren(new Option("Workspace", ""));
    for (const task of layout().tabs) destination.add(new Option(taskTitle(task), task.id));
    destination.value = view.tab;
    if (view.placement) {
      const destinations = byId("task-place-workspace");
      destinations.replaceChildren(new Option("This workspace", view.id));
      for (const ws of session.moveDestinations ?? []) {
        if (!ws.stopped && ws.id !== view.id) destinations.add(new Option(ws.name + " (" + ws.id.slice(0, 8) + ")", ws.id));
      }
      byId("task-place-name").value = "";
      byId("task-place-kind").value = "split";
      void loadDestination();
    }
    const target = byId("task-workspace");
    target.replaceChildren();
    for (const ws of session.moveDestinations ?? []) {
      if (!ws.stopped && ws.id !== view.id) target.add(new Option(ws.name + " (" + ws.id.slice(0, 8) + ")", ws.id));
    }
    byId("task-settings").hidden = !active();
    byId("task-workspace-title").value = storageGet(localStorage, workspaceKey(view.id)) ?? workspace().name;
    byId("task-current-name").value = active() && storageGet(localStorage, taskKey(view.id, view.tab)) !== active().name ? active().name : "";
    byId("task-remove").disabled = Boolean(active()?.panes.length);
    for (const direction of ["horizontal", "vertical"]) {
      byId("task-" + direction).setAttribute("aria-pressed", String(active()?.vertical === (direction === "vertical")));
    }
    byId("terminal-records").hidden = true;
    filter(selected);
    showDialog("terminal-organizer");
    if (view.records) void loadRecords(reviewed);
    void refresh();
  }
  on("organize-terminals", "click", () => organize(session.paneId));
  on("empty-organize", "click", () => organize(session.paneId));
  document.addEventListener("click", (event) => {
    const link = event.target.closest("a[data-peek-address]");
    if (!link || event.defaultPrevented) return;
    event.preventDefault();
    const address = link.dataset.peekAddress;
    const target = peekTarget(address);
    if (!target || addressFor(target.pane) !== address) {
      announce("Terminal unavailable in this workspace.", true);
      return;
    }
    organize(target.pane);
    if (list.value === target.pane) void peek(target.pane, address);
  });
  on("task-peek", "click", () => peek(list.value));
  async function peek(id, address) {
    const sequence = ++peekSequence;
    preview.hidden = false;
    preview.textContent = "Reading terminal…";
    try {
      const reply = address && await execute("terminal.snapshot", { pane_id: id }, { includeEpoch: true });
      const grid = address ? reply.value.Snapshot : await actionRpc("terminal.snapshot", { pane_id: id }, "Snapshot");
      if (sequence !== peekSequence) return;
      if (address && (addressFor(id) !== address || reply.epoch !== session.daemonEpoch)) {
        throw new Error("Terminal unavailable.");
      }
      if (!live(id) || grid.pane_id !== id) throw new Error("Terminal unavailable.");
      preview.textContent = grid.rows_data.map((row) => row.cells.map((cell) => cell.text).join("").trimEnd()).join("\n");
      preview.scrollTop = preview.scrollHeight;
    } catch (error) {
      if (sequence === peekSequence) preview.textContent = error.message;
    }
  }
  function perform(control, run) {
    on("task-" + control, "click", (event) => {
      void inDialog("terminal-organizer", "task-status", event.currentTarget, async () => {
        const id = list.value;
        if (reviewed.tasks !== layout() || reviewed.tab !== view.tab || reviewed.pane !== session.paneId || (id && !live(id))) {
          throw new Error("The selection changed. Reopen Organize to review it.");
        }
        await run(id);
        organizer.close();
      });
    });
  }
  function saveRecord(pane_id, edit) {
    return execute("terminal.save_records", { workspace_id: view.id,
      revision: reviewed.records.revision, pane_id, remove: false, ...edit });
  }
  function saveLabels(id, input) {
    const labels = byId(input).value.split(",").map((label) => label.trim()).filter(Boolean);
    return saveRecord(id, { labels });
  }
  perform("save-labels", (id) => saveLabels(id, "task-labels"));
  perform("save-record-labels", () => saveLabels(selectedRecord().pane_id, "task-record-labels"));
  perform("retain", () => saveRecord(selectedRecord().pane_id, { kept: !selectedRecord().kept }));
  perform("forget", () => saveRecord(selectedRecord().pane_id, { remove: true }));
  function showNeighbors() {
    if (!view.placement) return;
    const neighbors = byId("task-neighbor");
    const previous = neighbors.value;
    neighbors.replaceChildren();
    const tasks = reviewed?.destination?.tasks;
    for (const tab of tasks?.tabs ?? []) {
      for (const id of tab.panes) {
        if (id === list.value || tasks.parked.includes(id)) continue;
        neighbors.add(new Option([tab.name, tasks.names[id], id].filter(Boolean).join(" · "), id));
      }
    }
    if (previous && [...neighbors.options].some(({ value }) => value === previous)) neighbors.value = previous;
    const kind = byId("task-place-kind").value;
    byId("task-place").disabled = kind !== "new_workspace" && (!tasks || (kind === "split" && !neighbors.length));
    if (kind === "split" && tasks && !neighbors.length) neighbors.add(new Option("No other terminals in tasks", ""));
  }

  async function loadDestination() {
    const kind = byId("task-place-kind").value;
    const target = byId("task-place-workspace");
    target.hidden = kind === "new_workspace";
    byId("task-place-split").hidden = kind !== "split";
    const name = byId("task-place-name");
    name.hidden = kind === "split";
    name.placeholder = kind === "new_workspace" ? "Workspace name" : "Task name";
    const snapshot = reviewed.destination = { workspace_id: target.value };
    showNeighbors();
    if (target.hidden) return;
    try {
      snapshot.tasks = target.value === view.id ? reviewed.tasks :
        await execute("terminal.tasks", { workspace_id: snapshot.workspace_id });
      if (reviewed?.destination === snapshot) showNeighbors();
    } catch (error) {
      if (reviewed?.destination === snapshot) byId("task-status").textContent = error.message;
    }
  }
  on("task-place-kind", "change", loadDestination);
  on("task-place-workspace", "change", loadDestination);
  perform("place", async (pane_id) => {
    const v = view;
    const kind = byId("task-place-kind").value;
    const destination = { kind };
    if (kind !== "new_workspace") {
      const snapshot = reviewed.destination;
      if (!snapshot.tasks || snapshot.workspace_id !== byId("task-place-workspace").value) {
        throw new Error("Review the destination again.");
      }
      destination.workspace_id = snapshot.workspace_id;
      destination.revision = snapshot.tasks.revision;
    }
    if (kind === "split") {
      destination.neighbor = byId("task-neighbor").value;
      destination.direction = byId("task-direction").value;
      const share = byId("task-share");
      if (!share.value || !share.validity.valid) throw new Error("Enter a whole percentage from 15 to 85.");
      destination.ratio = share.valueAsNumber;
    } else {
      destination.name = byId("task-place-name").value.trim();
      if (!destination.name) throw new Error("Enter a name.");
    }
    await execute("terminal.place_pane", { workspace_id: v.id, pane_id, revision: reviewed.tasks.revision, destination });
    if (current(v)) await refreshWorkspace(true);
    if (current(v)) await refresh();
  });
  perform("transfer", async (pane_id) => {
    const original = reviewed;
    const destination = byId("task-workspace").value;
    const v = view;
    const target = await execute("terminal.tasks", { workspace_id: destination });
    if (!current(v) || original !== reviewed || !organizer.open || original.tasks !== layout() ||
        list.value !== pane_id || destination !== byId("task-workspace").value || !live(pane_id) ||
        original.pane !== session.paneId || original.tab !== view.tab) {
      throw new Error("The selection changed. Reopen Organize to review it.");
    }
    await execute("terminal.move_pane", { workspace_id: v.id, pane_id, destination,
      revision: original.tasks.revision, destination_revision: target.revision });
    if (current(v)) await refreshWorkspace(true);
  });
  perform("temporary", (id) => {
    view.temporary = { from: session.paneId, to: id };
    organizer.close();
    setPane(id);
    render();
    focusTerminalCapture();
  });
  perform("return", () => {
    const id = view.temporary?.from;
    view.temporary = null;
    organizer.close();
    if (live(id) && !parked(id)) {
      setPane(id);
      focusTerminalCapture();
    } else announce("The original terminal is no longer available.", true);
    render();
  });
  perform("hide", () => {
    const agents = watchAgents();
    if (!agents.size) return;
    view.hidden.set(view.tab || session.paneId, agents);
    organizer.close();
    choose("");
  });
  perform("open", (id) => { view.temporary = null; organizer.close(); setPane(id); focusTerminalCapture(); });
  function change(control, edit, revealSplit = false) {
    perform(control, (id) => {
      const { tasks: base, tab, pane } = reviewed;
      const currentNavigation = captureTerminalNavigation(view.id);
      const reveal = revealSplit && view.zoom.has(tab)
        ? () => currentNavigation() && view.tab === tab && session.paneId === pane
        : undefined;
      return save(base, (tasks, trees) => {
        edit(tasks, tasks.tabs.find((entry) => entry.id === tab), id, trees);
      }, reveal);
    });
  }
  change("park", (tasks, _, id) => {
    if (tasks.parked.includes(id)) tasks.parked = tasks.parked.filter((pane) => pane !== id);
    else tasks.parked.push(id);
  });
  change("rename-pane", (tasks, _, id) => {
    const name = byId("task-label").value.trim();
    if (name) tasks.names[id] = name;
    else delete tasks.names[id];
  });
  for (const [command, axis] of [["right", "horizontal"], ["below", "vertical"]]) {
    change(command, (_, tab, id, trees) => {
      const root = trees[tab.id] ?? flatTree(tab);
      const rest = mapTree(root, (leaf) => leaf === id ? null : { leaf });
      project(tab, trees, mapTree(rest, (leaf) => leaf === reviewed.pane
        ? { split: { axis, ratio: 50, first: { leaf }, second: { leaf: id } } } : { leaf }));
    }, true);
  }
  change("flatten", (_, tab, id, trees) => { delete trees[tab.id]; });
  function move(tasks, trees, id, destination) {
    if (!id) return;
    for (const tab of tasks.tabs) {
      if (trees[tab.id] && tab.panes.includes(id) && tab.id === destination) continue;
      tab.panes = tab.panes.filter((pane) => pane !== id);
      if (tab.id === destination) tab.panes.push(id);
      if (!trees[tab.id]) continue;
      const root = mapTree(trees[tab.id], (leaf) => leaf === id ? null : { leaf });
      project(tab, trees, tab.id === destination
        ? { split: { axis: "horizontal", ratio: 50, first: root, second: { leaf: id } } } : root);
    }
  }
  change("move", (tasks, _, id, trees) => move(tasks, trees, id, byId("task-destination").value));
  change("create", (tasks, _, id, trees) => {
    const name = byId("task-name").value.trim();
    if (!name) throw new Error("Enter a task name.");
    const tab = { id: crypto.randomUUID(), name, panes: [], vertical: false, ratio: 50 };
    tasks.tabs.push(tab);
    move(tasks, trees, id, tab.id);
  });
  change("swap", (_, tab, id) => swap(tab, id, reviewed.pane));
  perform("set-title", () => {
    localStorage.setItem(workspaceKey(view.id), byId("task-workspace-title").value.trim());
    redrawRail();
    render();
  });
  perform("rename", async () => {
    const tab = active();
    const key = taskKey(view.id, tab.id);
    const name = byId("task-current-name").value.trim();
    if (name) {
      await save(layout(), (tasks) => { tasks.tabs.find((item) => item.id === tab.id).name = name; });
      if (storageGet(localStorage, key) !== null) localStorage.removeItem(key);
    } else {
      localStorage.setItem(key, tab.name);
    }
    render();
  });
  change("remove", (tasks, current) => { tasks.tabs = tasks.tabs.filter((tab) => tab.id !== current.id); });
  change("vertical", (_, tab) => { tab.vertical = true; }, true);
  change("horizontal", (_, tab) => { tab.vertical = false; }, true);

  return { applyView, placement, projectPane, prepare, forSelection, installSelection, observe, drawTabs, visible, fallback, follow, parked, layout, active, resize, toggleZoom,
    resizeTree,
    visibleTree,
    supportsImage: () => current(view) && view.image,
    supportsCommit: () => current(view) && view.commit,
    supportsChanges: () => current(view) && view.changes,
    supportsFiles: () => current(view) && view.files,
    zoomed: () => view?.zoom.has(view.tab),
    join: (base, tab, id) => save(base, (tasks, trees) => move(tasks, trees, id, tab)),
  };
}
