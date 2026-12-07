import { filePngLink, safeTerminalLink } from "./workbench-terminal-links.js";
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
    const previous = runs.at(-1);
    if (previous?.key === key && cell.width === 1) {
      previous.text += cell.text || " ";
    } else {
      runs.push({
        key, col, fg, bg, flags, url, imagePath, printedLink, isCursor, highlighted,
        background: inverse ? cell.fg : cell.bg, width: cell.width, text: cell.text || " ",
      });
    }
  }
  return runs;
}

function runElement(run) {
  const external = run.url && safeTerminalLink(run.url);
  const href = run.imagePath ? "#image-peek" : external;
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
    part.title = run.imagePath || href;
    if (run.printedLink) part.draggable = false;
  }
  if (run.width > 1) {
    part.classList.add("fixed-cell");
    part.style.setProperty("--cells", run.width);
  }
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
    part.style.backgroundColor = run.bg;
  }
  if (run.flags.has("BOLD")) part.style.fontWeight = "bold";
  if (run.flags.has("ITALIC")) part.style.fontStyle = "italic";
  const decoration = [run.flags.has("UNDERLINE") || href ? "underline" : "", run.flags.has("STRIKETHROUGH") ? "line-through" : ""].filter(Boolean);
  if (decoration.length) part.style.textDecoration = decoration.join(" ");
  if (run.flags.has("DIM")) part.style.opacity = ".65";
  return part;
}

export function rowNode(row, cursor, highlights = [], printedLinks = []) {
  const node = element("span");
  node.className = "terminal-row";
  node.dataset.row = row.abs_row;
  for (const run of cellRuns(row, cursor, highlights, printedLinks)) node.append(runElement(run));
  return node;
}
