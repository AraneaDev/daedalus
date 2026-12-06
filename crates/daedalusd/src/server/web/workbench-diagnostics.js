import { localClipboardWrite } from "./workbench-client-local.js";
import { diagnosticsSections } from "./workbench-diagnostics-report.js";
import { byId, element, on } from "./workbench-ui.js";
import {
  execute, inspectSession, observePersistence, session,
} from "./workbench.js";

let diagnosticsRequest = 0;
let diagnosticsReport;
let diagnosticsFreshness;
const diagnosticsRefreshMessage = "The daemon connection changed while reading diagnostics. Refresh diagnostics to try again.";
const diagnosticsWorkspaceMessage = "The workspace changed. Refresh diagnostics to try again.";

function showDiagnosticsFreshness() {
  const last = diagnosticsFreshness;
  const time = last?.epoch === session.eventCursor?.epoch && (!session.daemonEpoch || last?.epoch === session.daemonEpoch) && last?.workspace === session.workspaceId
    ? last?.time : null;
  byId("diagnostics-freshness").textContent = "Last successful refresh · " + (time ?? "Unavailable");
}

function clearDiagnosticsReport() {
  diagnosticsReport = null;
  const copy = byId("diagnostics-copy");
  const results = byId("diagnostic-results");
  if (document.activeElement === copy || results.contains(document.activeElement)) {
    byId("diagnostics-refresh").focus({ preventScroll: true });
  }
  copy.disabled = true;
  results.removeAttribute("tabindex");
  results.replaceChildren();
}

async function refreshDiagnostics(captureSettingsPanel) {
  const dialog = byId("settings");
  if (!dialog.open || byId("settings-diagnostics").hidden) return;
  const settingsPanelIsCurrent = captureSettingsPanel();
  const target = session.workspaceId;
  const generation = session.workspaceGeneration;
  const ticket = ++diagnosticsRequest;
  const isCurrentPanel = () => settingsPanelIsCurrent() && ticket === diagnosticsRequest;
  const isCurrentWorkspace = () => target === session.workspaceId && generation === session.workspaceGeneration;
  const isCurrent = () => isCurrentPanel() && isCurrentWorkspace();
  const startingEpoch = session.eventCursor?.epoch;
  const startingConnectionEpoch = session.daemonEpoch;
  const connectionChanged = (...replyEpochs) => new Set([
    startingEpoch, startingConnectionEpoch, session.eventCursor?.epoch, session.daemonEpoch, ...replyEpochs,
  ].filter(Boolean)).size > 1;
  const results = byId("diagnostic-results");
  const status = byId("diagnostics-status");
  clearDiagnosticsReport();
  showDiagnosticsFreshness();
  results.setAttribute("aria-busy", "true");
  status.textContent = "Loading diagnostics…";
  try {
    const [inspection, workspace] = await Promise.all([
      inspectSession(),
      target ? execute("workspace.inspect", { workspace_id: target }, { includeEpoch: true }) : null,
    ]);
    if (!isCurrent()) return;
    const coherent = () => !connectionChanged(inspection.epoch, workspace?.epoch);
    if (!coherent()) {
      status.textContent = diagnosticsRefreshMessage;
      return;
    }
    observePersistence(inspection);
    diagnosticsFreshness = { workspace: target, epoch: inspection.epoch, time: new Date().toISOString().slice(11, 19) + " UTC" };
    showDiagnosticsFreshness();
    const sections = diagnosticsSections(inspection.session, workspace?.value, session.actionEvents);
    results.replaceChildren(...sections.map(([title, lines, icon], index) => {
      const section = element("section");
      const heading = element("h3", title);
      heading.className = "dialog-icon";
      heading.dataset.icon = icon;
      heading.id = "diagnostics-section-" + index;
      section.setAttribute("aria-labelledby", heading.id);
      const list = element("ul");
      list.replaceChildren(...lines.map((line) => element("li", line)));
      section.append(heading, list);
      return section;
    }));
    diagnosticsReport = {
      text: sections.map(([title, lines]) => [title, ...lines].join("\n")).join("\n\n"),
      isCurrent: () => isCurrent() && coherent(),
      isCurrentWorkspace,
    };
    results.tabIndex = 0;
    byId("diagnostics-copy").disabled = false;
    status.textContent = "";
  } catch (error) {
    if (isCurrent()) status.textContent = connectionChanged() ? diagnosticsRefreshMessage : error.message;
  } finally {
    if (isCurrentPanel()) {
      showDiagnosticsFreshness();
      results.removeAttribute("aria-busy");
      if (!isCurrentWorkspace()) status.textContent = diagnosticsWorkspaceMessage;
    }
  }
}

function invalidateDiagnosticsReport() {
  if (!byId("settings").open || byId("settings-diagnostics").hidden || !diagnosticsReport || diagnosticsReport.isCurrent()) return;
  const message = diagnosticsReport.isCurrentWorkspace() ? diagnosticsRefreshMessage : diagnosticsWorkspaceMessage;
  clearDiagnosticsReport();
  showDiagnosticsFreshness();
  byId("diagnostics-status").textContent = message;
}

async function copyDiagnostics() {
  invalidateDiagnosticsReport();
  const report = diagnosticsReport;
  if (!report?.isCurrent()) return;
  let message = "Copied diagnostics to clipboard.";
  try {
    await localClipboardWrite(report.text);
  } catch {
    message = "Could not copy diagnostics to the clipboard.";
  }
  if (report.isCurrent()) byId("diagnostics-status").textContent = message;
}

export function startDiagnostics(captureSettingsPanel) {
  const refresh = () => refreshDiagnostics(captureSettingsPanel);
  on("diagnostics-refresh", "click", () => void refresh());
  on("diagnostics-copy", "click", () => void copyDiagnostics());
  document.addEventListener("workbench:connection", invalidateDiagnosticsReport);
  document.addEventListener("workbench:events", invalidateDiagnosticsReport);
  document.addEventListener("workbench:workspace", invalidateDiagnosticsReport);
  return refresh;
}
