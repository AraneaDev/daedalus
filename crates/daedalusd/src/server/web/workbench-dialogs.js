import { byId } from "./workbench-ui.js";

export function createWorkbenchDialogs({ focusWorkspaceRailControl, terminalTabCloseFocus }) {
  const dialogs = [...document.querySelectorAll("dialog")];
  const dialogOrigins = new WeakMap();
  window.addEventListener("resize", () => {
    if (dialogs.some((dialog) => dialog.open)) {
      const root = document.documentElement;
      root.toggleAttribute("data-modal-scroll-gutter", root.scrollHeight > root.clientHeight);
    }
  });

  function showDialog(id, origin = document.activeElement) {
    const dialog = byId(id);
    if (dialog.open) return;
    if (!dialogs.some((item) => item.open)) {
      // Locking page scroll should not change the terminal viewport width.
      const root = document.documentElement;
      root.toggleAttribute("data-modal-scroll-gutter", innerWidth > root.clientWidth);
    }
    dialogOrigins.set(dialog, origin);
    dialog.showModal();
  }
  // The control focus returns to when a dialog closes.
  function setDialogOrigin(dialog, origin) {
    dialogOrigins.set(dialog, origin);
  }
  function dialogOrigin(dialog) {
    return dialogOrigins.get(dialog);
  }
  function forgetDialogOrigin(dialog) {
    dialogOrigins.delete(dialog);
  }
  function swapDialog(from, to) {
    const dialog = byId(from);
    const origin = dialogOrigins.get(dialog);
    dialog.close();
    showDialog(to, origin);
  }

  for (const dialog of dialogs) {
    dialog.addEventListener("cancel", (event) => {
      if (dialog.dataset.busy) event.preventDefault();
    });
    dialog.addEventListener("close", () => {
      if (dialogs.some((dialog) => dialog.open)) return;
      document.documentElement.removeAttribute("data-modal-scroll-gutter");
      const origin = dialogOrigins.get(dialog);
      const target = origin?.matches(".terminal-tab-close") ? terminalTabCloseFocus(origin) : origin;
      const focused = document.activeElement;
      if (focused === document.body || focused === origin || dialog.contains(focused)) {
        if (target?.isConnected && target.getClientRects().length && !target.disabled) {
          focusWorkspaceRailControl(target);
        } else if (dialog.id === "commands") {
          byId("open-commands").focus({ preventScroll: true });
        }
      }
    });
    for (const cancel of dialog.querySelectorAll("[data-close]")) {
      cancel.addEventListener("click", () => { if (!dialog.dataset.busy) dialog.close(); });
    }
  }
  async function inDialog(id, statusId, trigger, run, pendingMessage = "") {
    const dialog = byId(id);
    if (dialog.dataset.busy) return;
    const status = byId(statusId);
    const moveFocus = pendingMessage && trigger === document.activeElement;
    dialog.dataset.busy = "true";
    if (!pendingMessage) dialog.setAttribute("aria-busy", "true");
    status.textContent = pendingMessage;
    if (trigger) trigger.disabled = true;
    if (moveFocus) status.focus({ preventScroll: true });
    try {
      await run();
    } catch (error) {
      status.textContent = error.message;
    } finally {
      delete dialog.dataset.busy;
      dialog.removeAttribute("aria-busy");
      if (trigger) trigger.disabled = false;
      if (moveFocus && dialog.open && document.activeElement === status && trigger.isConnected) {
        trigger.focus({ preventScroll: true });
      }
    }
  }

  return { dialogOrigin, dialogs, forgetDialogOrigin, inDialog, setDialogOrigin, showDialog, swapDialog };
}
