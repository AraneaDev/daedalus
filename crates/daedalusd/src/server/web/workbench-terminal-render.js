import { drawBranch } from "./workbench-terminal-branches.js";
import { filePngLink, peekTarget, safeTerminalLink } from "./workbench-terminal-links.js";
import { element } from "./workbench-ui.js";

function terminalRgb(color) {
  if (color.Rgb) return color.Rgb;
  const index = color.Indexed;
  if (index < 232) {
    const value = index - 16;
    const channel = (component) => component === 0 ? 0 : 55 + 40 * component;
    return [Math.floor(value / 36), Math.floor(value / 6) % 6, value % 6].map(channel);
  }
  const gray = 8 + (index - 232) * 10;
  return [gray, gray, gray];
}

function terminalColor(color, fallback) {
  if (!color || color === "Default") return fallback;
  if (color.Indexed < 16) return "var(--ansi-" + color.Indexed + ")";
  return "rgb(" + terminalRgb(color).join(" ") + ")";
}

function terminalLuminance([red, green, blue]) {
  const linear = (channel) => {
    const value = channel / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
}

function terminalHexLuminance(color) {
  return terminalLuminance([1, 3, 5].map((start) => parseInt(color.slice(start, start + 2), 16)));
}

const terminalContrast = (a, b) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
const terminalInkTokens = ["terminal-text", "well", "accent"];
const adaptiveTerminalRuns = new WeakMap();
let terminalThemeLuminance;

function applyAdaptiveTerminalInk(part, { token, background }) {
  const bg = background.Indexed < 16
    ? terminalThemeLuminance.ansi[background.Indexed]
    : terminalLuminance(terminalRgb(background));
  const readableInk = terminalContrast(terminalThemeLuminance.ink[token], bg) >= 4.5;
  const fallback = terminalContrast(0, bg) > terminalContrast(1, bg) ? "#000" : "#fff";
  part.style.setProperty("--terminal-run-ink", readableInk ? "var(--" + token + ")" : fallback);
}

export function refreshAdaptiveTerminalInk(root, colors) {
  const css = getComputedStyle(root);
  terminalThemeLuminance = {
    ansi: colors.map(terminalHexLuminance),
    ink: Object.fromEntries(terminalInkTokens.map((token) =>
      [token, terminalHexLuminance(css.getPropertyValue("--" + token).trim())])),
  };
  for (const part of root.querySelectorAll("[data-adaptive-ink]")) {
    applyAdaptiveTerminalInk(part, adaptiveTerminalRuns.get(part));
  }
}

// The first link span that covers `col`, as `links.find` would.
function linkAt(links, col) {
  for (const link of links) {
    if (link.start <= col && col < link.end) return link;
  }
  return undefined;
}

// Merge a row's cells into styled runs: adjacent single-width cells with the same look share one run.
export function cellRuns(row, cursor, highlights = [], printedLinks = []) {
  const runs = [];
  const explicitLinks = (row.links ?? []).map((link) => ({ ...link, imagePath: filePngLink(link.url) }));
  for (let col = 0; col < row.cells.length; col++) {
    const cell = row.cells[col];
    if (!cell.width) continue;
    const flags = new Set(typeof cell.flags === "string" ? cell.flags.split(" | ") : []);
    let fg = terminalColor(cell.fg, "var(--terminal-text)");
    let bg = terminalColor(cell.bg, "var(--well)");
    const inverse = flags.has("INVERSE");
    if (inverse) [fg, bg] = [bg, fg];
    const explicitLink = linkAt(explicitLinks, col);
    const printedLink = explicitLink ? undefined : linkAt(printedLinks, col);
    const url = (explicitLink ?? printedLink)?.url;
    const imagePath = (explicitLink ?? printedLink)?.imagePath;
    const isCursor = cursor != null && col <= cursor && cursor < col + cell.width;
    let highlighted = 0;
    for (const [start, end, active] of highlights) {
      if (col + cell.width <= start || col >= end) continue;
      highlighted = active ? 2 : 1;
      if (active) break;
    }
    const key = JSON.stringify([cell.flags, fg, bg, url, imagePath, Boolean(printedLink), isCursor, highlighted, cell.width]);
    const branch = cell.width === 1 && /^[\uf5d0-\uf60d]$/u.test(cell.text);
    const previous = runs.at(-1);
    if (previous?.key === key && cell.width === 1 && !branch && !previous.branch) {
      previous.text += cell.text || " ";
    } else {
      runs.push({
        key, col, fg, bg, flags, branch, url, imagePath, printedLink, isCursor, highlighted,
        background: inverse ? cell.fg : cell.bg, width: cell.width, text: cell.text || " ",
      });
    }
  }
  return runs;
}

function runElement(run) {
  const external = run.url && safeTerminalLink(run.url);
  const peek = run.url && peekTarget(run.url);
  const href = peek ? "#task-preview" : run.imagePath ? "#image-peek" : external;
  const part = element(href ? "a" : "span", run.text);
  part.className = "terminal-cells";
  if (href) {
    part.href = href;
    part.dataset.column = run.col;
    if (run.imagePath) {
      part.dataset.previewImage = run.imagePath;
      part.dataset.agentAction = "terminal.preview_image";
    }
    if (external) {
      part.target = "_blank";
      part.rel = "noopener noreferrer";
    }
    if (peek) {
      part.dataset.peekAddress = run.url;
      part.dataset.agentAction = "terminal.snapshot";
    }
    part.title = peek ? run.url : run.imagePath || href;
    if (run.printedLink) part.draggable = false;
  }
  if (run.width > 1 || run.branch) {
    part.classList.add("fixed-cell");
    part.style.setProperty("--cells", run.width);
  }
  if (run.branch) drawBranch(part, run);
  if (run.isCursor) part.classList.add("terminal-cursor");
  if (run.highlighted) part.classList.add("terminal-match");
  if (run.highlighted === 2) part.classList.add("terminal-match-active");
  const defaultInk = run.fg === "var(--terminal-text)" || run.fg === "var(--well)";
  if (defaultInk && run.background && run.background !== "Default" && !run.flags.has("DIM")) {
    const token = run.fg === "var(--well)" ? "well" : href ? "accent" : "terminal-text";
    const ink = { token, background: run.background };
    part.dataset.adaptiveInk = "";
    adaptiveTerminalRuns.set(part, ink);
    applyAdaptiveTerminalInk(part, ink);
  } else if (run.fg !== "var(--terminal-text)") {
    part.style.color = run.fg;
  }
  if (run.bg !== "var(--well)") {
    part.classList.add("terminal-colored-background");
    part.style.setProperty("--cell-background", run.bg);
  }
  if (run.flags.has("BOLD")) part.style.fontWeight = "bold";
  if (run.flags.has("ITALIC")) part.style.fontStyle = "italic";
  const decoration = [run.flags.has("UNDERLINE") || href ? "underline" : "", run.flags.has("STRIKETHROUGH") ? "line-through" : ""].filter(Boolean);
  if (decoration.length) part.style.textDecoration = decoration.join(" ");
  if (run.flags.has("DIM")) part.style.opacity = ".65";
  return part;
}

// Admit normalized RGBA PNGs before invoking the browser decoder. Count every
// placement, including the ones whose row nodes survive a delta.
function imagePixels(png) {
  try {
    const header = atob(png.slice(0, 36));
    if (!header.startsWith("\x89PNG\r\n\x1a\n\0\0\0\rIHDR") || header.slice(24, 26) !== "\x08\x06") return 0;
    const size = new DataView(Uint8Array.from(header, (byte) => byte.charCodeAt(0)).buffer);
    const width = size.getUint32(16);
    const height = size.getUint32(20);
    return width <= 2048 && height <= 2048 ? width * height : 0;
  } catch {
    return 0;
  }
}

const uint = (value) => Number.isInteger(value) && value >= 0 && value <= 0xffffffff;

function remainingAnimationBytes({ frames, current, loops, playing, loading = false, revision, elapsed_ms = 0 }, png, bytes) {
  if (!Array.isArray(frames) || !frames.length || frames.length > 64 || frames[0]?.png !== png
    || !uint(current) || current >= frames.length || !uint(loops) || typeof playing !== "boolean" || typeof loading !== "boolean"
    || !Number.isSafeInteger(revision) || revision < 0 || !Number.isSafeInteger(elapsed_ms) || elapsed_ms < 0) return -1;
  for (const frame of frames) {
    if (!uint(frame?.duration_ms) || typeof frame.png !== "string"
      || frame.png.length + 64 > bytes || !imagePixels(frame.png)
      || frame.png.slice(0, 32) !== png.slice(0, 32)) return -1;
    bytes -= frame.png.length + 64;
  }
  return bytes;
}

export function terminalImageBudget() {
  let bytes = 2 * 1024 * 1024;
  let pixels = 4 * 1024 * 1024;
  let placements = 64;
  return (row) => {
    if (!Array.isArray(row.images)) return 0;
    let count = 0;
    for (const image of row.images) {
      if (!placements || !image) break;
      const { col, cols, rows, row_offset, png, x_offset = 0, y_offset = 0, z = 0, animation } = image;
      if (![col, cols, rows, row_offset].every((n) => Number.isInteger(n) && n >= 0 && n <= 65535)
        || !cols || cols > 512 || rows > 512 || row_offset >= rows || col >= row.cells.length
        || !uint(x_offset) || !uint(y_offset) || !uint(z + 0x80000000) || !uint(image.id)
        || typeof png !== "string" || png.length + 128 > bytes) break;
      const area = imagePixels(png);
      if (!area || area > 1024 * 1024 || area > pixels) break;
      const left = bytes - png.length - 128;
      const available = animation ? remainingAnimationBytes(animation, png, left) : left;
      const total = area * (animation?.frames?.length ?? 1);
      if (available < 0 || total > pixels) break;
      pixels -= total;
      bytes = available;
      placements--;
      count++;
    }
    return count;
  };
}

// The DOM is the decode queue. Removed rows drop out automatically, and
// rapid replacement can leave at most one obsolete bitmap in flight.
let decoding = false;
let enqueueOrder = 0;

// Replacing an unstarted frame keeps its queue position. A fast loop cannot
// jump ahead of static images or animation frames waiting in other panes.
function nextCanvas() {
  let first;
  for (const canvas of document.querySelectorAll(".terminal-image canvas[data-pending]")) {
    if (!first || canvas.order < first.order) first = canvas;
  }
  return first;
}

async function decodeTerminalImages() {
  if (decoding) return;
  decoding = true;
  try {
    let canvas;
    while ((canvas = nextCanvas())) {
      delete canvas.dataset.pending;
      let bitmap;
      try {
        const binary = atob(canvas.png);
        const bytes = new Uint8Array(binary.length);
        for (let i = 0; i < bytes.length; i++) bytes[i] = binary.charCodeAt(i);
        delete canvas.png;
        bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
        // A newer frame may already be queued. Present this one until it is
        // ready even when decoding takes longer than the frame duration.
        if (!canvas.isConnected) continue;
        canvas.width = bitmap.width;
        canvas.height = bitmap.height;
        canvas.getContext("2d").drawImage(bitmap, 0, 0);
      } catch {
        canvas.parentElement?.remove();
      } finally {
        bitmap?.close();
      }
    }
  } finally {
    decoding = false;
  }
}

// The final visible frame needs no wake-up, even during its own duration.
export function animationFrame({ frames, current, loops, playing, loading = false }, elapsed) {
  if (playing && loading) {
    let boundary = 0;
    for (let index = current; index < frames.length - 1; index++) {
      boundary += frames[index].duration_ms;
      if (elapsed < boundary) return [index, boundary];
    }
    return [frames.length - 1, null];
  }
  const cycle = frames.reduce((sum, frame) => sum + frame.duration_ms, 0);
  if (!playing || !cycle) return [current, null];
  const end = loops ? cycle * loops : Infinity;
  const position = Math.min(Math.floor(elapsed), end - 1);
  let deadline = position - position % cycle;
  for (let i = 0; i < frames.length; i++) {
    const index = (current + i) % frames.length;
    const duration = frames[index].duration_ms;
    deadline += duration;
    if (position < deadline) return [index, deadline < end && duration < cycle ? deadline : null];
  }
}

// Keep only bounded numeric clocks across row replacement and pane switches.
// No frame data or DOM references survive through this cache.
const starts = new Map();
function animationStart(key, elapsed = 0) {
  const start = starts.get(key) ?? performance.now() - elapsed;
  starts.delete(key);
  starts.set(key, start);
  if (starts.size > 1024) starts.delete(starts.keys().next().value);
  return start;
}

function queueImage(canvas, png) {
  canvas.png = png;
  if (canvas.dataset.pending != null) return;
  canvas.order = ++enqueueOrder;
  canvas.dataset.pending = "";
  queueMicrotask(decodeTerminalImages);
}

function animatedClip(animation, key) {
  if (!customElements.get("terminal-animation")) {
    customElements.define("terminal-animation", class extends HTMLElement {
      update = () => {
        clearTimeout(this.timer);
        this.timer = null;
        if (!this.visible || document.hidden || !this.isConnected) return;
        const elapsed = performance.now() - this.start;
        const [index, deadline] = animationFrame(this.animation, elapsed);
        if (index !== this.index) {
          this.index = index;
          queueImage(this.firstElementChild, this.animation.frames[index].png);
        }
        if (deadline != null) this.timer = setTimeout(this.update, Math.min(2147483647, Math.ceil(deadline - elapsed)));
      };

      connectedCallback() {
        this.observer = new IntersectionObserver(([entry]) => {
          this.visible = entry.isIntersecting;
          this.update();
        });
        this.observer.observe(this);
        document.addEventListener("visibilitychange", this.update);
      }

      disconnectedCallback() {
        this.visible = false;
        this.update();
        this.observer.disconnect();
        document.removeEventListener("visibilitychange", this.update);
      }
    });
  }
  const node = element("terminal-animation");
  node.animation = animation;
  node.start = animationStart(key, animation.elapsed_ms);
  return node;
}

function terminalImage(image, width, remaining, pane) {
  const { col, cols, rows, row_offset, png, x_offset = 0, y_offset = 0, z = 0, animation } = image;
  const clip = animation ? animatedClip(animation, JSON.stringify([pane, image.id, animation.revision])) : element("span");
  clip.className = "terminal-image";
  clip.layer = z;
  clip.setAttribute("aria-hidden", "true");
  const columns = (count) => "calc(" + count + " * 1ch * var(--terminal-width, 1))";
  clip.style.left = columns(col);
  clip.style.width = columns(Math.min(cols, width - col));
  clip.style.height = Math.min(rows - row_offset, remaining) + "lh";
  const canvas = element("canvas");
  const x = "min(" + x_offset + "px, " + columns(1) + " - 1px)";
  const y = "min(" + y_offset + "px, 1lh - 1px)";
  canvas.style.left = x;
  canvas.style.top = "calc(" + y + " - " + row_offset + "lh)";
  canvas.style.width = "calc(" + columns(cols) + " - " + x + ")";
  canvas.style.height = "calc(" + rows + "lh - " + y + ")";
  if (!animation) queueImage(canvas, png);
  clip.append(canvas);
  return clip;
}

// Each pane has a single stacking context. Reserve a slot for explicit
// backgrounds between the two negative image layers, and zero for text.
export function layerImages(output) {
  const images = [...output.querySelectorAll(".terminal-image")].sort((a, b) => a.layer - b.layer);
  const background = -1 - images.filter((image) => image.layer < 0 && image.layer >= -1073741824).length;
  output.style.setProperty("--cell-layer", background);
  let layer = -1 - images.filter((image) => image.layer < 0).length;
  for (const image of images) {
    if (layer === background) layer++;
    if (layer === 0) layer++;
    image.style.zIndex = layer++;
  }
}

// A disconnected terminal keeps selectable text. Drop the decoded surfaces
// and their source frames together, including any rows behind a history page.
export function releaseTerminalImages(output, ...pages) {
  let released = false;
  function release(row) {
    if (!row?.images?.length) return;
    delete row.images;
    released = true;
  }
  for (const page of pages) page?.forEach(release);
  for (const node of output.children) release(node.row);
  for (const image of output.querySelectorAll(".terminal-image")) image.remove();
  return released;
}

export function rowNode(row, cursor, highlights = [], printedLinks = [], count = 0, remaining = 0, pane) {
  const node = element("span");
  node.className = "terminal-row";
  node.dataset.row = row.abs_row;
  for (const run of cellRuns(row, cursor, highlights, printedLinks)) node.append(runElement(run));
  for (let i = 0; i < count; i++) node.append(terminalImage(row.images[i], row.cells.length, remaining, pane));
  return node;
}
