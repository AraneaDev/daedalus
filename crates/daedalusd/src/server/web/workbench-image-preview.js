import { byId } from "./workbench-ui.js";

export const imageTabId = "image-preview";
const imageTargetChanged = "The terminal changed before the image opened.";

export function createImagePreview({
  currentPane, currentWorkspace, currentWorkspaceId, terminal, screen,
  execute, rpc, announce, paneSummary, setPane, captureTerminalNavigation,
  toggleSearch, renderTerminalTabs, focusTerminalCapture,
}) {
  const imagePeek = byId("image-peek");
  let imageRequest = 0;
  let imageTab = null;
  let imageTabSelected = false;

  function selectImageTab(selected) {
    if (selected && !imageTab) return;
    if (selected && !byId("search-form").hidden) toggleSearch({ open: false, restoreFocus: false });
    imageTabSelected = selected;
    imagePeek.hidden = !selected;
    renderTerminalTabs(currentWorkspace());
  }

  function imagePreviewTarget(isCurrent) {
    const workspace = currentWorkspaceId();
    const generation = terminal.generation;
    const request = ++imageRequest;
    return { workspace, request, isCurrent: () => request === imageRequest && workspace === currentWorkspaceId()
      && generation === terminal.generation && (!isCurrent || isCurrent()) };
  }

  async function readImagePreview(target, path) {
    if (!target?.isCurrent()) throw new Error(imageTargetChanged);
    const image = rpc(await execute("terminal.preview_image", {
      workspace_id: target.workspace, path,
    }), "ImagePreview");
    if (!target.isCurrent()) throw new Error(imageTargetChanged);
    return image;
  }

  function showImagePreview(image, origin) {
    const canvas = byId("image-preview");
    canvas.width = image.width;
    canvas.height = image.height;
    canvas.style.setProperty("--image-preview-width", image.width * 2 + "px");
    canvas.getContext("2d").putImageData(new ImageData(Uint8ClampedArray.from(image.rgba), image.width, image.height), 0, 0);
    const name = origin.path.split("/").at(-1);
    imageTab = { ...origin, workspace: currentWorkspaceId(), name };
    selectImageTab(true);
    byId("close-image-peek")?.focus({ preventScroll: true });
  }

  document.addEventListener("click", async (event) => {
    const link = event.target instanceof Element && event.target.closest("a[data-preview-image]");
    if (!link || event.defaultPrevented) return;
    event.preventDefault();
    const targetPane = link.closest(".split-pane")?.dataset.pane ?? currentPane();
    if (!targetPane || !paneSummary(targetPane)) return;
    const { previewImage: path, column } = link.dataset;
    const origin = { path, column, pane: targetPane, row: link.closest(".terminal-row")?.dataset.row };
    if (targetPane !== currentPane()) setPane(targetPane);
    else terminal.paneSelection++;
    const target = imagePreviewTarget(captureTerminalNavigation(currentWorkspaceId()));
    try {
      showImagePreview(await readImagePreview(target, path), origin);
    } catch (error) {
      if (target.isCurrent()) announce(error.message, true);
    }
  });

  function closeImagePeek() {
    const origin = imageTab;
    const wasSelected = imageTabSelected;
    imageTab = null;
    imageRequest++;
    selectImageTab(false);
    if (!wasSelected) {
      byId("terminals").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
      return;
    }
    const link = origin?.pane === currentPane() && [...screen.querySelectorAll("a[data-preview-image]")].find((candidate) =>
      candidate.dataset.previewImage === origin.path && candidate.dataset.column === origin.column
      && candidate.closest(".terminal-row")?.dataset.row === origin.row);
    if (link) link.focus({ preventScroll: true });
    else focusTerminalCapture();
  }

  // Invalidates a preview read that is still in flight.
  function cancelRead() {
    imageRequest++;
  }

  // Drops the preview tab without rendering the tab strip.
  function discardTab() {
    imageTab = null;
    imageTabSelected = false;
    imagePeek.hidden = true;
  }

  return {
    selectImageTab, closeImagePeek, cancelRead, discardTab,
    tab: () => imageTab,
    selected: () => imageTabSelected,
  };
}
