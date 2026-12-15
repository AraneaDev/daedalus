import { playAlert } from "./workbench-personalization.js";
import { button, byId, element, storageGet, storageSet } from "./workbench-ui.js";

// In-page notices remain available even if system notifications are denied.
// Keep delivery separate from completion reads. Dismissal and muting consume
// the alert for this tab, leaving the underlying item in the inbox.
const notices = byId("inbox-alerts");
const receiptKey = "daedalus.inbox.alerts";
let previous = new Map();
try {
  previous = new Map(JSON.parse(storageGet(sessionStorage, receiptKey)));
} catch { /* Ignore damaged session data. */ }

for (const state of ["blocked", "done"]) {
  const toggle = byId("alert-" + state);
  const preference = "daedalus.inbox.alert." + state;
  function apply(value) {
    toggle.checked = value !== "false";
    if (!toggle.checked) {
      for (const row of [...notices.children]) if (row.dataset.state === state) row.remove();
    }
  }
  apply(storageGet(localStorage, preference));
  toggle.addEventListener("change", () => {
    apply(String(toggle.checked));
    storageSet(localStorage, preference, String(toggle.checked));
  });
  window.addEventListener("storage", (event) => {
    if (event.key === preference) apply(event.newValue);
  });
}

export function dismissAlert(key) {
  for (const row of [...notices.children]) if (row.dataset.key === key) row.remove();
}

export function syncAlerts(workspaces, items, activate) {
  const current = new Map();
  let notify = false;
  // Overrides temporarily hide program reports. Retain the highest revision
  // until the pane disappears, independently of any visible or muted alert.
  for (const workspace of workspaces) {
    for (const pane of workspace.panes) {
      const id = JSON.stringify([workspace.id, pane.id]);
      const highest = Math.max(previous.get(id)?.highest ?? 0, pane.program_status?.revision ?? 0);
      if (highest > 0) current.set(id, { highest });
    }
  }
  const visible = new Set([...notices.children].map((row) => row.dataset.key));
  for (const item of items) {
    const id = JSON.stringify([item.workspace, item.pane]);
    const last = previous.get(id);
    current.set(id, { ...current.get(id), alert: item.alert, key: item.key, revision: item.revision });
    if (last?.key === item.key) continue;
    // A fallback waiting signal and an explicit blocked report may describe
    // the same transition. Two distinct explicit revisions are independent.
    const sameWait = last?.alert === item.alert && (last.revision == null || item.revision == null);
    if (sameWait ? !visible.has(last.key) : item.revision <= last?.highest) continue;
    if (!byId("alert-" + item.alert).checked) continue;
    const row = element("div");
    row.dataset.state = item.alert;
    row.dataset.key = item.key;
    const open = button([item.reason, item.label, item.source].join(" · "), () =>
      void activate(item, () => row.isConnected));
    open.title = item.pane;
    row.append(open, button("Dismiss", () => row.remove()));
    notices.append(row);
    notify = true;
  }
  if (notify) playAlert();
  const active = new Set(items.map(({ key }) => key));
  for (const row of [...notices.children]) if (!active.has(row.dataset.key)) row.remove();
  const serialized = JSON.stringify([...current]);
  if (serialized !== JSON.stringify([...previous])) storageSet(sessionStorage, receiptKey, serialized);
  previous = current;
}

export function clearAlerts() {
  notices.replaceChildren();
}
