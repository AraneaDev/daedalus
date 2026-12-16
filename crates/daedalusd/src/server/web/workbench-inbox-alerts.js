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

for (const state of ["blocked", "done", "custom"]) {
  const toggle = byId("alert-" + state);
  const preference = "daedalus.inbox.alert." + state;
  function apply(value) {
    toggle.checked = value !== "false";
    if (!toggle.checked) {
      if (state === "custom") byId("custom-alerts").replaceChildren();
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

const delivered = new Set();
const recent = [];

export function showCustomAlert({ event_id, title, body, corner, sound }) {
  if (delivered.has(event_id)) return true;
  const now = performance.now();
  while (recent.length && recent[0] <= now - 10000) recent.shift();
  if (!byId("alert-custom").checked || recent.length >= 4) return false;

  const container = byId("custom-alerts");
  let stack = container.querySelector('[data-corner="' + corner + '"]');
  if (!stack) {
    stack = element("div");
    stack.dataset.corner = corner;
    container.append(stack);
  }
  const row = element("article");
  row.append(button("Dismiss", () => row.remove()), element("strong", title), element("span", body));
  stack.prepend(row);
  stack.scrollTop = 0;
  setTimeout(() => row.remove(), 15000);
  delivered.add(event_id);
  if (delivered.size > 256) delivered.delete(delivered.values().next().value);
  recent.push(now);
  const played = sound !== false && playAlert();
  if (sound === true && !played) {
    row.append(element("div", "Sound unavailable"));
  }
  return true;
}
