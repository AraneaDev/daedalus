import { showCustomAlert } from "./workbench-inbox-alerts.js";
import { parseWorkbenchJson } from "./workbench-json.js";
import { byId, downloadToml, on } from "./workbench-ui.js";
import { announce, originLabels, session as workbenchSession, sessionId, showDialog, terminalTasks } from "./workbench.js";

const localTextLimit = 256 * 1024;
const localCommandPath = "/api/v2/client/command";
const localDialog = byId("client-local-approval");
let localCredential = null;
let localPollCommand = "poll";
let localPrompt = null;
let localBusy = false;
let localPageActive = true;
let localPollGeneration = 0;
let localDecision = 0;

class LocalFailure extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

function localText(text) {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length > localTextLimit) {
    throw new LocalFailure("too_large", "Text exceeds 256 KiB.");
  }
  if (new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes) !== text) {
    throw new LocalFailure("invalid_text", "Clipboard text cannot be encoded as UTF-8.");
  }
  return text;
}

function localClipboardRead() {
  if (!navigator.clipboard?.readText) throw new LocalFailure("unavailable", "Clipboard is unavailable.");
  return navigator.clipboard.readText();
}

function localClipboardWrite(text) {
  if (!navigator.clipboard?.writeText) throw new LocalFailure("unavailable", "Clipboard is unavailable.");
  return navigator.clipboard.writeText(text);
}

async function localReadToml(file, limit = localTextLimit, preserveBOM = true) {
  if (file.size > limit) throw new LocalFailure("too_large", "The selected TOML file exceeds the size limit.");
  const bytes = await file.arrayBuffer();
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: preserveBOM }).decode(bytes);
  } catch {
    throw new LocalFailure("invalid_text", "The selected file is not UTF-8.");
  }
}

async function readTomlFile(input, missing) {
  const file = input.files?.[0];
  if (!file) throw new Error(missing);
  return localReadToml(file, 2 * 1024 * 1024, false);
}

async function localPickToml() {
  const input = byId("client-local-file");
  input.value = "";
  const file = await new Promise((resolve, reject) => {
    const controller = new AbortController();
    const options = { signal: controller.signal, once: true };
    const timer = setTimeout(() => {
      controller.abort();
      reject(new LocalFailure("unavailable", "The file picker did not return a selection."));
    }, 14 * 60 * 1000);
    const complete = (selected) => {
      clearTimeout(timer);
      controller.abort();
      resolve(selected);
    };
    input.addEventListener("change", () => complete(input.files[0]), options);
    input.addEventListener("cancel", () => complete(null), options);
    try {
      if (input.showPicker) input.showPicker();
      else input.click();
    } catch (error) {
      clearTimeout(timer);
      controller.abort();
      reject(error);
    }
  });
  input.value = "";
  if (!file) return null;
  if (!/^[^ /\\:<>"|?*\x00-\x1f\x7f-\x9f][^/\\:<>"|?*\x00-\x1f\x7f-\x9f]*\.toml$/i.test(file.name)
      || new TextEncoder().encode(file.name).length > 255) {
    throw new LocalFailure("invalid_file", "Choose a file with a TOML basename.");
  }
  return { type: "selected_file", basename: file.name, text: await localReadToml(file) };
}

async function localSaveToml(basename, text) {
  if (!window.showSaveFilePicker) {
    downloadToml(text, basename);
    return { type: "download_started" };
  }
  const handle = await window.showSaveFilePicker({
    suggestedName: basename,
    types: [{ description: "TOML document", accept: { "application/toml": [".toml"] } }],
    excludeAcceptAllOption: true,
  });
  if (!/\.toml$/i.test(handle.name)) throw new LocalFailure("invalid_file", "Choose a TOML filename.");
  const writer = await handle.createWritable();
  try {
    await writer.write(text);
    await writer.close();
  } catch (error) {
    await writer.abort().catch(() => {});
    throw error;
  }
  return { type: "done" };
}

function localOpenUrl(url) {
  const target = window.open("about:blank", "_blank");
  if (!target) throw new LocalFailure("permission_denied", "The browser blocked opening the link.");
  target.opener = null;
  target.location.replace(url);
}

async function runLocalOperation(request) {
  switch (request.action) {
    case "clipboard.read_text":
      return { type: "clipboard_text", text: localText(await localClipboardRead()) };
    case "clipboard.write_text":
      await localClipboardWrite(request.text);
      return { type: "done" };
    case "file.pick_open":
      return localPickToml();
    case "file.pick_save":
      return localSaveToml(request.basename, request.text);
    case "app.open_url":
      localOpenUrl(request.url);
      return { type: "done" };
    default:
      throw new LocalFailure("unavailable", "This operation is unavailable in the browser.");
  }
}

function runApprovedLocalOperation(request) {
  if (navigator.userActivation && !navigator.userActivation.isActive) {
    return Promise.reject(new LocalFailure("permission_denied", "Browser user activation expired."));
  }
  return runLocalOperation(request);
}

function localHeaders(credential) {
  return { Authorization: "Bearer " + credential, "Content-Type": "application/json" };
}

async function localPost(path, credential, body) {
  const response = await fetch(path, {
    method: "POST", headers: localHeaders(credential), body: JSON.stringify(body),
    signal: AbortSignal.timeout(5000),
  });
  if (!response.ok) throw response.status;
  return parseWorkbenchJson(await response.text());
}

function clearLocalPrompt() {
  localPrompt = null;
  if (localDialog.open) {
    localDialog.close();
    byId("client-local-target").textContent = "";
  }
}

function showLocalPrompt(prompt) {
  if (!prompt) {
    clearLocalPrompt();
    return;
  }
  if (localPrompt?.approval_id === prompt.approval_id) {
    if (performance.now() >= localPrompt.expiresAt) clearLocalPrompt();
    return;
  }
  const request = prompt.request;
  const kind = request.kind === "workspace" ? "Workspace TOML" : "Widget-template TOML";
  const writeBytes = () => new TextEncoder().encode(request.text).length;
  const presentation = {
    "clipboard.read_text": () => ["Read clipboard text", "Clipboard text will be returned to the requester.", "Share clipboard once"],
    "clipboard.write_text": () => ["Write clipboard text", "Replace the clipboard with " + writeBytes() + " bytes of text.", "Replace clipboard once"],
    "file.pick_open": () => ["Open " + kind, "The selected filename and file text will be returned to the requester.", "Choose TOML file"],
    "file.pick_save": () => ["Save " + kind, request.basename + " · " + writeBytes() + " bytes", "Save TOML once"],
    "app.open_url": () => ["Open link", request.url, "Open link once"],
  };
  if (!Object.hasOwn(presentation, request.action)) return;
  clearLocalPrompt();
  localPrompt = { ...prompt, expiresAt: performance.now() + prompt.expires_in_ms };
  const [title, target, approve] = presentation[request.action]();
  byId("client-local-title").textContent = title;
  let requester = "Requester details unavailable";
  if (prompt.requester === "http") requester = "Requested through the authenticated workbench";
  else if (["human_authenticated", "automation_authenticated"].includes(prompt.requester)) {
    requester = "Requested by " + (originLabels[prompt.requester] ?? prompt.requester);
  }
  byId("client-local-requester").textContent = requester;
  byId("client-local-target").textContent = target;
  byId("client-local-approve").textContent = approve;
  showDialog("client-local-approval");
}

function validViewerText(value, limit, multiline = false) {
  return typeof value === "string" && value.trim().length > 0 &&
    !/[\p{Cc}\p{Cs}\p{Bidi_Control}\u2028\u2029]/u.test(multiline ? value.replace(/[\n\t]/g, "") : value) &&
    new TextEncoder().encode(value).length <= limit;
}

const feedback = byId("feedback-draft");
const draft = byId("feedback-text");
const feedbackStatus = byId("feedback-status");
let draftIdentity = null;

function applyViewerRequest(request) {
  if (request.action === "pane.view") return terminalTasks.applyView(request);
  if (request.action === "notification.show") {
    const corner = request.corner ?? "top-right";
    return validViewerText(request.event_id, 128) && validViewerText(request.title, 128) &&
      validViewerText(request.body, 1024) && (request.sound == null || typeof request.sound === "boolean") &&
      ["top-left", "top-right", "bottom-left", "bottom-right"].includes(corner) &&
      showCustomAlert({ ...request, corner });
  }
  if (document.querySelector("dialog[open]") ||
      !["person", "agent"].includes(request.origin) || !validViewerText(request.text, 4096, true)) return false;
  byId("feedback-origin").textContent = request.origin === "agent"
    ? "An agent prepared this draft. Check its contents carefully." : "Requester marked this draft as personal.";
  draftIdentity = Symbol();
  draft.readOnly = false;
  draft.value = request.text;
  feedbackStatus.textContent = "";
  showDialog("feedback-draft");
  return true;
}

on("feedback-draft", "close", () => {
  if (feedback.open) return;
  draftIdentity = null;
  draft.value = "";
});
async function copyFeedback(event, open) {
  if (!event.isTrusted || !feedback.open || draft.readOnly ||
      (navigator.userActivation && !navigator.userActivation.isActive)) return;
  if (!validViewerText(draft.value, 4096, true)) {
    feedbackStatus.textContent = "Enter up to 4096 UTF-8 bytes without control or direction override characters.";
    return;
  }
  // Clipboard permission can remain pending after Cancel or Escape, even into a later draft.
  const identity = draftIdentity;
  feedbackStatus.textContent = "Copying…";
  draft.readOnly = true;
  try {
    await localClipboardWrite(draft.value);
    if (!feedback.open || identity !== draftIdentity) return;
    if (open) localOpenUrl("https://github.com/AraneaDev/daedalus/issues/new");
    feedback.close();
  } catch (error) {
    if (!feedback.open || identity !== draftIdentity) return;
    feedbackStatus.textContent = error instanceof LocalFailure ? error.message : "Could not copy. Select and copy the draft manually.";
  } finally {
    if (identity === draftIdentity) draft.readOnly = false;
  }
}
on("feedback-copy", "click", (event) => void copyFeedback(event, false));
on("feedback-open", "click", (event) => void copyFeedback(event, true));

async function pollLocalClient(generation) {
  const session = localCredential;
  try {
    if (!session) {
      const reply = await localPost("/api/v2/client/register", workbenchSession.token, {
        session_id: sessionId, clipboard: Boolean(navigator.clipboard?.readText && navigator.clipboard?.writeText),
      });
      if (generation === localPollGeneration) {
        localCredential = reply.credential;
        localPollCommand = reply.poll_interactive === true ? "poll_interactive"
          : reply.poll_viewer === true ? "poll_viewer" : "poll";
      }
    } else if (!localBusy) {
      const decision = localDecision;
      const started = performance.now();
      const reply = await localPost(localCommandPath, session, { command: localPollCommand });
      if (generation === localPollGeneration && decision === localDecision && !localBusy) {
        const prompt = reply.value;
        const action = prompt?.request.action;
        const viewer = localPollCommand !== "poll" && action === "pane.view";
        const interactive = localPollCommand === "poll_interactive" &&
          ["notification.show", "feedback.draft"].includes(action);
        if (!viewer && !interactive) {
          showLocalPrompt(prompt);
          return;
        }
        const { approval_id } = prompt;
        await localPost(localCommandPath, session, { command: "begin", approval_id });
        const applied = generation === localPollGeneration && decision === localDecision &&
          localCredential === session && performance.now() - started < prompt.expires_in_ms &&
          applyViewerRequest(prompt.request);
        const outcome = applied ? { state: "completed", result: { type: "done" } }
          : { state: "failed", result: "unavailable" };
        await localPost(localCommandPath, session, { command: "finish", approval_id, outcome });
      }
    } else {
      // A native browser picker can remain open while the tab renews its lease.
      await localPost(localCommandPath, session, { command: "poll" });
    }
  } catch (error) {
    if (generation === localPollGeneration && session === localCredential) {
      clearLocalPrompt();
      if (error === 403) localCredential = null;
    }
  } finally {
    if (localPageActive && generation === localPollGeneration) {
      setTimeout(() => void pollLocalClient(generation), 500);
    }
  }
}

function takeLocalPrompt() {
  const prompt = localPrompt;
  clearLocalPrompt();
  if (!prompt || performance.now() >= prompt.expiresAt) return null;
  ++localDecision;
  return prompt;
}

async function declineLocalPrompt() {
  const prompt = takeLocalPrompt();
  if (!prompt) return;
  localBusy = true;
  try {
    await localPost(localCommandPath, localCredential, { command: "decline", approval_id: prompt.approval_id });
  } catch {
    announce("The local request is no longer available.", true);
  } finally {
    localBusy = false;
  }
}

on("client-local-approve", "click", (event) => {
  if (!event.isTrusted) return;
  const prompt = takeLocalPrompt();
  const credential = localCredential;
  if (!prompt || !credential) return;
  localBusy = true;
  // Claim the live approval before accessing anything, while still in the
  // trusted click. Awaiting a network task can lose browser user activation.
  try {
    const claim = new XMLHttpRequest();
    claim.open("POST", localCommandPath, false);
    for (const [name, value] of Object.entries(localHeaders(credential))) claim.setRequestHeader(name, value);
    claim.send(JSON.stringify({ command: "begin", approval_id: prompt.approval_id }));
    if (claim.status !== 200) throw new Error("Approval is no longer actionable.");
  } catch {
    localBusy = false;
    announce("The local request is no longer available.", true);
    return;
  }
  void runApprovedLocalOperation(prompt.request).then(
    (value) => value ? { state: "completed", result: value } : { state: "cancelled" },
    (error) => {
      if (error.name === "AbortError") return { state: "cancelled" };
      const code = error instanceof LocalFailure ? error.code
        : ["NotAllowedError", "SecurityError"].includes(error.name) ? "permission_denied" : "io";
      announce(error instanceof LocalFailure ? error.message : "The browser could not complete the local action.", true);
      return { state: "failed", result: code };
    },
  ).then((outcome) => localPost(localCommandPath, credential, {
    command: "finish", approval_id: prompt.approval_id, outcome,
  })).catch(() => {
    announce("The daemon did not confirm the local action result.", true);
    if (localCredential === credential) {
      // Revoking the lease leaves an accepted result alone and makes an
      // unconfirmed running request indeterminate.
      localCredential = null;
      void localPost(localCommandPath, credential, { command: "disconnect" }).catch(() => {});
    }
  })
    .finally(() => { localBusy = false; });
});
on("client-local-decline", "click", () => void declineLocalPrompt());
localDialog.addEventListener("cancel", (event) => {
  event.preventDefault();
  void declineLocalPrompt();
});

window.addEventListener("pagehide", () => {
  localPageActive = false;
  if (feedback.open) feedback.close();
  draft.value = "";
  byId("custom-alerts").replaceChildren();
  ++localPollGeneration;
  clearLocalPrompt();
  if (localCredential) {
    void fetch(localCommandPath, {
      method: "POST", headers: localHeaders(localCredential), keepalive: true,
      body: JSON.stringify({ command: "disconnect" }),
    }).catch(() => {});
    localCredential = null;
  }
});
window.addEventListener("pageshow", (event) => {
  if (event.persisted && workbenchSession.token) {
    localPageActive = true;
    void pollLocalClient(++localPollGeneration);
  }
});
function startLocalClient() {
  if (workbenchSession.token) void pollLocalClient(++localPollGeneration);
}

export {
  localClipboardRead, localClipboardWrite, localReadToml, readTomlFile, startLocalClient,
};
