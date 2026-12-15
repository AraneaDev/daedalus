import { button, byId, element, on } from "./workbench-ui.js";

export function createReview({ session, execute, supportsFiles }) {
  const toggle = byId("toggle-files");
  const drawer = byId("review");
  const list = byId("files-list");
  const content = byId("file-content");
  const status = byId("files-status");
  const detail = byId("file-status");
  let target;
  let page;
  let sequence = 0;

  function clearPreview() {
    content.hidden = true;
    content.textContent = "";
    detail.textContent = "";
  }

  function clearPage() {
    clearPreview();
    page = null;
    list.replaceChildren();
    byId("files-path").textContent = "";
    byId("files-fallback").hidden = true;
    byId("files-up").disabled = true;
    byId("files-previous").onclick = null;
    byId("files-next").onclick = null;
    byId("files-previous").hidden = true;
    byId("files-next").hidden = true;
    status.textContent = "";
  }

  // Every navigation invalidates both kinds of reads, even when returning to
  // the same pane or reopening the same file before a reply arrives.
  function sync() {
    const pane = session.activeWorkspace?.panes.find(({ id }) => id === session.paneId);
    toggle.hidden = typeof pane?.status !== "string" || pane.status === "exited" || !supportsFiles();
    const next = toggle.hidden ? null : {
      workspace_id: session.workspaceId, pane_id: pane.id,
      cwd: pane.cwd, epoch: session.daemonEpoch, generation: session.workspaceGeneration,
    };
    if (target && next && Object.keys(next).every((key) => target[key] === next[key])) return;
    target = next;
    sequence++;
    clearPage();
    if (!target) {
      drawer.hidden = true;
      toggle.setAttribute("aria-expanded", "false");
    } else if (!drawer.hidden) {
      browse();
    }
  }

  async function read(action, fields, render, message) {
    const ticket = ++sequence;
    const { workspace_id, pane_id } = target;
    try {
      const result = await execute(action, { workspace_id, pane_id, ...fields });
      if (ticket === sequence) render(result);
    } catch (error) {
      if (ticket === sequence) message.textContent = error.message;
    }
  }

  function preview(relative, row) {
    clearPreview();
    list.querySelector("[aria-current]")?.removeAttribute("aria-current");
    row.setAttribute("aria-current", "true");
    detail.textContent = "Reading " + relative + "…";
    read("files.preview", { relative }, ({ text, truncated, size }) => {
      const label = text == null ? "Binary file" : !text ? "Empty file" : truncated ? "Preview truncated at 256 KiB" : "";
      detail.textContent = [relative, size.toLocaleString() + " bytes", label].filter(Boolean).join(" · ");
      if (!text) return;
      content.textContent = text;
      content.hidden = false;
      content.scrollTo(0, 0);
    }, detail);
  }

  function entryRow({ name, kind, size }) {
    const relative = page.relative ? page.relative + "/" + name : name;
    const folder = kind === "directory";
    const row = button("", () => folder ? browse(relative) : preview(relative, row),
      folder ? "files.list" : "files.preview", folder ? "folder" : null);
    row.disabled = !folder && kind !== "file";
    row.append(element("bdi", name), element("small", kind === "file" ? size.toLocaleString() + " B" : kind));
    return row;
  }

  function browse(relative = null, offset = 0) {
    if (!target) return;
    const moveFocus = list.contains(document.activeElement) ||
      ["files-previous", "files-next", "files-up"].includes(document.activeElement.id);
    if (moveFocus) byId("files-follow").focus();
    clearPage();
    status.textContent = "Loading files…";
    read("files.list", { relative, offset }, (result) => {
      page = result;
      byId("files-path").textContent = page.relative || "Workspace root";
      byId("files-fallback").hidden = !page.fallback;
      byId("files-up").disabled = !page.relative;
      list.replaceChildren(...page.entries.map(entryRow));
      list.scrollTop = 0;
      status.textContent = page.entries.length ? "Entries " + (offset + 1) + "–" + (offset + page.entries.length) : "Empty folder";
      byId("files-previous").hidden = offset === 0;
      byId("files-next").hidden = page.next_offset == null;
      byId("files-previous").onclick = () => browse(page.relative, Math.max(0, offset - 200));
      byId("files-next").onclick = () => browse(page.relative, page.next_offset);
      if (moveFocus && document.activeElement === byId("files-follow")) list.querySelector("button:enabled")?.focus();
    }, status);
  }

  function toggleDrawer() {
    drawer.hidden = !drawer.hidden;
    toggle.setAttribute("aria-expanded", String(!drawer.hidden));
    if (drawer.hidden) {
      sequence++;
      clearPage();
      toggle.focus();
    } else {
      byId("files-follow").focus();
      browse();
    }
  }

  on("toggle-files", "click", toggleDrawer);
  on("files-close", "click", toggleDrawer);
  on("files-follow", "click", () => browse());
  on("files-up", "click", () => browse(page.relative.split("/").slice(0, -1).join("/")));
  on("review", "keydown", (event) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    toggleDrawer();
  });
  document.addEventListener("workbench:connection", sync);
  return { sync };
}
