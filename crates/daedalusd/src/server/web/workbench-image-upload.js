import { byId, on } from "./workbench-ui.js";

async function encodePng(file) {
  if (!file || file.size < 33 || file.size > 1024 * 1024) throw new Error("Select a PNG of up to 1 MiB.");
  const bytes = new Uint8Array(await file.arrayBuffer());
  const header = new DataView(bytes.buffer);
  const width = header.getUint32(16);
  const height = header.getUint32(20);
  if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a ||
      header.getUint32(12) !== 0x49484452 || !width || !height || width > 8192 || height > 8192 ||
      width * height > 16 * 1024 * 1024 || header.getUint32(bytes.length - 8) !== 0x49454e44) {
    throw new Error("Select a valid PNG within the image dimensions limit.");
  }
  try {
    const bitmap = await createImageBitmap(file);
    bitmap.close();
  } catch {
    throw new Error("The browser could not decode this PNG.");
  }
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(binary);
}

export function startImageUpload({
  session, terminal, paneSummary, labeledPanes, execute, inDialog, swapDialog, showDialog, supportsImage,
  rejectStaleTerminalMenu, captureTerminalNavigation, captureConnection, announce,
}) {
  const dialog = byId("image-upload");
  const input = byId("image-file");
  let reviewed;
  function targetLabel(workspace, pane) {
    const label = labeledPanes(workspace.panes).find(([entry]) => entry.id === pane)?.[1];
    return "Host · " + location.host + "\n" + workspace.name + " · " + workspace.id + "\n" + label + " · " + pane;
  }
  function review(file) {
    const { workspaceId, activeWorkspace, paneId, daemonEpoch } = session;
    reviewed = { workspace_id: workspaceId, pane_id: paneId, epoch: daemonEpoch,
      navigation: captureTerminalNavigation(workspaceId), selection: terminal.paneSelection,
      connection: captureConnection(), label: targetLabel(activeWorkspace, paneId) };
    input.value = "";
    if (file) {
      const transfer = new DataTransfer();
      transfer.items.add(file);
      input.files = transfer.files;
    }
    input.dispatchEvent(new Event("change"));
    byId("image-target").textContent = reviewed.label;
    byId("image-upload-status").textContent = "";
  }
  on("paste-image", "click", () => {
    if (rejectStaleTerminalMenu() || !supportsImage()) return;
    review();
    swapDialog("terminal-menu", "image-upload");
  });
  function checkTarget(target) {
    if (!dialog.open || !supportsImage() || !target || target !== reviewed || !target.navigation() ||
        session.paneId !== target.pane_id || terminal.paneSelection !== target.selection ||
        typeof paneSummary()?.status !== "string" || paneSummary().status === "exited" ||
        target.connection !== captureConnection() || target.epoch !== session.daemonEpoch ||
        targetLabel(session.activeWorkspace, target.pane_id) !== target.label) {
      throw new Error("The terminal or connection changed. Reopen Paste image to confirm the destination.");
    }
  }
  on("image-upload-confirm", "click", async (event) => {
    if (dialog.dataset.busy) return;
    const target = reviewed;
    const picker = byId("image-file-picker");
    picker.disabled = true;
    try {
      await inDialog(dialog.id, "image-upload-status", event.currentTarget, async () => {
        checkTarget(target);
        const png = await encodePng(input.files[0]);
        const { workspace_id, pane_id } = target;
        checkTarget(target);
        const state = await execute("workspace.state", { workspace_id }, { includeEpoch: true });
        const workspace = state.value.WorkspaceResolved;
        checkTarget(target);
        if (!target.epoch || target.epoch !== state.epoch || workspace?.id !== workspace_id ||
            !workspace.panes.some((pane) => pane.id === pane_id && typeof pane.status === "string" && pane.status !== "exited") ||
            targetLabel(workspace, pane_id) !== target.label) {
          throw new Error("The destination changed or closed. Reopen Paste image.");
        }
        const result = await execute("terminal.paste_image", { workspace_id, pane_id, png }, { replayUnconfirmed: false });
        if (result !== "Ok") throw new Error("The daemon did not confirm the image paste.");
        dialog.close();
        announce("Image path pasted into " + pane_id + ".");
      }, "Checking image and destination…");
    } finally { picker.disabled = false; }
  });
  on("image-upload", "close", () => {
    if (!dialog.open) { input.value = ""; reviewed = null; }
  });
  return (file) => {
    if (document.querySelector("dialog[open]")) return;
    if (!supportsImage()) return announce("Image paste is unavailable for this terminal.", true);
    review(file);
    showDialog(dialog.id);
  };
}
