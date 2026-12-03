import { element, safeHttpUrl } from "./workbench-ui.js";

function validWorkspacePngPath(text) {
  return /[^/]+\.png$/i.test(text) && !text.startsWith("//") && !text.split("/").includes("..")
    && !/[\\\p{Cc}]/u.test(text) && new TextEncoder().encode(text).length <= 4096;
}

function terminalColor(color, fallback) {
  if (!color || color === "Default") return fallback;
  if (color.Rgb) return "rgb(" + color.Rgb.join(" ") + ")";
  const index = color.Indexed;
  if (index < 16) return "var(--ansi-" + index + ")";
  if (index < 232) {
    const value = index - 16;
    const channel = (component) => component === 0 ? 0 : 55 + 40 * component;
    return "rgb(" + [Math.floor(value / 36), Math.floor(value / 6) % 6, value % 6].map(channel).join(" ") + ")";
  }
  const gray = 8 + (index - 232) * 10;
  return "rgb(" + [gray, gray, gray].join(" ") + ")";
}

function printedUrl(value) {
  if (value.length > 8192 || /\p{Cc}/u.test(value)) return null;
  const pairs = { ")": "(", "]": "[", "}": "{" };
  const balance = { ")": 0, "]": 0, "}": 0 };
  for (const [close, open] of Object.entries(pairs)) {
    balance[close] = value.split(close).length - value.split(open).length;
  }
  let end = value.length;
  while (end) {
    const last = value[end - 1];
    if (".,;:!?".includes(last)) {
      end--;
    } else if (balance[last] > 0) {
      balance[last]--;
      end--;
    } else {
      break;
    }
  }
  const url = value.slice(0, end);
  return /^https?:\/\/[^./?#]/.test(url) && safeHttpUrl(url) ? url : null;
}

const linkRowText = new WeakMap();
function terminalRowLinkText(row) {
  if (linkRowText.has(row)) return linkRowText.get(row);
  let text = "";
  const end = row.wrap_column ?? row.cells.length;
  for (let col = 0; col < end; col++) {
    const cell = row.cells[col];
    if (cell?.width) text += cell.text || " ";
  }
  linkRowText.set(row, text);
  return text;
}

function printedLinkColumns(row, start, end, link) {
  let offset = 0;
  let span;
  for (let col = 0; offset < end && col < row.cells.length; col++) {
    const cell = row.cells[col];
    if (!cell.width) continue;
    offset += (cell.text || " ").length;
    if (offset > start) {
      span ??= { start: col, ...link };
      span.end = col + cell.width;
    }
  }
  return span;
}

function* printedLinksInText(text, truncated) {
  for (const match of text.matchAll(/https?:\/\/[^\s<>"'`]+/g)) {
    if (truncated && match.index + match[0].length === text.length) continue;
    const url = printedUrl(match[0]);
    if (url) yield { start: match.index, length: url.length, link: { url } };
  }
  if (!/\.png/i.test(text)) return;
  for (const match of text.matchAll(/\S+/g)) {
    if (truncated && match.index + match[0].length === text.length) continue;
    const leading = match[0].match(/^[([{<"'`]+/)?.[0].length ?? 0;
    const path = match[0].slice(leading).replace(/[)\]}>"'`,;:.]+$/, "");
    if (!validWorkspacePngPath(path) || /[:?#]/.test(path)) continue;
    yield { start: match.index + leading, length: path.length, link: { imagePath: path } };
  }
}

function filePngLink(url) {
  const raw = /^file:\/\/(?:localhost)?(\/[^?#]*)$/.exec(url)?.[1];
  if (!raw) return null;
  try {
    const path = decodeURIComponent(raw);
    return validWorkspacePngPath(path) ? path : null;
  } catch {
    return null;
  }
}

function printedTerminalLinks(rows) {
  const links = new Map();
  for (let first = 0; first < rows.length; ) {
    if (!rows[first]) {
      first++;
      continue;
    }
    let last = first;
    const segments = [];
    let text = "";
    do {
      const row = rows[last];
      const line = terminalRowLinkText(row);
      segments.push({ row, offset: text.length, length: line.length });
      text += line;
      last++;
    } while (rows[last]?.abs_row === rows[last - 1].abs_row + 1
      && (rows[last - 1].wraps || rows[last - 1].wrap_column != null));
    if (text.includes("http") || /\.png/i.test(text)) {
      const final = rows[last - 1];
      for (const { start, length: linkLength, link } of printedLinksInText(text, final.wraps || final.wrap_column != null)) {
        const end = start + linkLength;
        for (const { row, offset, length } of segments) {
          if (offset >= end || offset + length <= start) continue;
          const span = printedLinkColumns(row, start - offset, Math.min(end - offset, length), link);
          if (!links.has(row)) links.set(row, []);
          links.get(row).push(span);
        }
      }
    }
    first = last;
  }
  return links;
}

function rowNode(row, cursor, highlights = [], printedLinks = []) {
  const node = element("span");
  node.className = "terminal-row";
  node.dataset.row = row.abs_row;
  const runs = [];
  const explicitLinks = (row.links ?? []).map((link) => ({ ...link, imagePath: filePngLink(link.url) }));
  for (let col = 0; col < row.cells.length; col++) {
    const cell = row.cells[col];
    if (!cell.width) continue;
    const flags = new Set(typeof cell.flags === "string" ? cell.flags.split(" | ") : []);
    let fg = terminalColor(cell.fg, "var(--terminal-text)");
    let bg = terminalColor(cell.bg, "var(--well)");
    if (flags.has("INVERSE")) [fg, bg] = [bg, fg];
    const includesCell = ({ start, end }) => start <= col && col < end;
    const explicitLink = explicitLinks.find(includesCell);
    const printedLink = explicitLink ? undefined : printedLinks.find(includesCell);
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
      runs.push({ key, col, fg, bg, flags, url, imagePath, printedLink, isCursor, highlighted, width: cell.width, text: cell.text || " " });
    }
  }
  for (const run of runs) {
    const external = run.url && safeHttpUrl(run.url);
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
    if (run.fg !== "var(--terminal-text)") part.style.color = run.fg;
    if (run.bg !== "var(--well)") part.style.backgroundColor = run.bg;
    if (run.flags.has("BOLD")) part.style.fontWeight = "bold";
    if (run.flags.has("ITALIC")) part.style.fontStyle = "italic";
    const decoration = [run.flags.has("UNDERLINE") || href ? "underline" : "", run.flags.has("STRIKETHROUGH") ? "line-through" : ""].filter(Boolean);
    if (decoration.length) part.style.textDecoration = decoration.join(" ");
    if (run.flags.has("DIM")) part.style.opacity = ".65";
    node.append(part);
  }
  return node;
}

export function terminalSelectionRange(output) {
  const selection = getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1) return null;
  const range = selection.getRangeAt(0);
  return output.contains(range.startContainer) && output.contains(range.endContainer) ? range : null;
}

function terminalRowTextOffset(row, container, offset) {
  const prefix = document.createRange();
  prefix.selectNodeContents(row);
  prefix.setEnd(container, offset);
  return prefix.toString().length;
}

export function selectedTerminalText(output) {
  const range = terminalSelectionRange(output);
  if (!range) return null;
  const parts = [];
  let previous = null;
  for (const node of output.children) {
    if (!range.intersectsNode(node)) continue;
    const row = node.row;
    if (!row) return null;
    const text = node.textContent;
    const start = node.contains(range.startContainer) ? terminalRowTextOffset(node, range.startContainer, range.startOffset) : 0;
    let end = node.contains(range.endContainer) ? terminalRowTextOffset(node, range.endContainer, range.endOffset) : text.length;
    if (row.wrap_column != null) {
      const retained = row.cells.slice(0, row.wrap_column).reduce((length, cell) =>
        cell.width ? length + (cell.text || " ").length : length, 0);
      end = Math.min(end, retained);
    }
    if (previous && !previous.wraps && previous.wrap_column == null) parts.push("\n");
    parts.push(text.slice(start, end));
    previous = row;
  }
  return previous ? parts.join("") : null;
}

export function reconcileTerminalRows(output, rows, focusFallback, cursor, highlights) {
  const focused = document.activeElement;
  const focusedLink = focused instanceof HTMLAnchorElement && output.contains(focused) ? {
    row: focused.closest(".terminal-row")?.dataset.row,
    column: focused.dataset.column,
    href: focused.href,
    imagePath: focused.dataset.previewImage,
  } : null;
  const printedLinks = printedTerminalLinks(rows);
  rows.forEach((row, index) => {
    if (!row) return;
    const column = cursor?.visible && index === cursor.row ? cursor.col : null;
    const spans = highlights?.get(row.abs_row);
    const highlight = spans?.length ? JSON.stringify(spans) : null;
    const links = printedLinks.get(row);
    const printed = links ? JSON.stringify(links) : null;
    const old = output.children[index];
    if (old?.row === row && old.cursor === column && old.highlight === highlight && old.printed === printed) return;
    const node = rowNode(row, column, spans, links);
    Object.assign(node, { row, cursor: column, highlight, printed });
    if (old) old.replaceWith(node);
    else output.append(node);
  });
  while (output.children.length > rows.length) output.lastElementChild.remove();
  if (focusedLink && !output.contains(focused)) {
    const row = [...output.children].find((node) => node.dataset.row === focusedLink.row);
    const replacement = row && [...row.querySelectorAll("a")].find((link) =>
      link.href === focusedLink.href && link.dataset.column === focusedLink.column
        && link.dataset.previewImage === focusedLink.imagePath);
    (replacement ?? focusFallback).focus({ preventScroll: true });
  }
}
