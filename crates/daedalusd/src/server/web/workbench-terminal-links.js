export function safeTerminalLink(url) {
  try {
    const link = new URL(url);
    return ["http:", "https:"].includes(link.protocol) ? link.href : null;
  } catch { return null; }
}

const uuid = "[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}";
const peekPattern = new RegExp("^daedalus://peek/(" + uuid + ")/(" + uuid + ")/(" + uuid + ")$");

export function peekTarget(address) {
  const match = peekPattern.exec(address);
  return match && { epoch: match[1], workspace: match[2], pane: match[3] };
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
  return /^https?:\/\/[^./?#]/.test(url) && safeTerminalLink(url) ? url : null;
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
  if (!/\.png/i.test(text) && !text.includes("daedalus://peek/")) return;
  for (const match of text.matchAll(/\S+/g)) {
    if (truncated && match.index + match[0].length === text.length) continue;
    const leading = match[0].match(/^[([{<"'`]+/)?.[0].length ?? 0;
    const path = match[0].slice(leading).replace(/[)\]}>"'`,;:.]+$/, "");
    if (peekTarget(path)) {
      yield { start: match.index + leading, length: path.length, link: { url: path } };
      continue;
    }
    if (!validWorkspacePngPath(path) || /[:?#]/.test(path)) continue;
    yield { start: match.index + leading, length: path.length, link: { imagePath: path } };
  }
}

export function filePngLink(url) {
  const raw = /^file:\/\/(?:localhost)?(\/[^?#]*)$/.exec(url)?.[1];
  if (!raw) return null;
  try {
    const path = decodeURIComponent(raw);
    return validWorkspacePngPath(path) ? path : null;
  } catch {
    return null;
  }
}

export function printedTerminalLinks(rows) {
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
    if (text.includes("http") || text.includes("daedalus://peek/") || /\.png/i.test(text)) {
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

function validWorkspacePngPath(text) {
  return /[^/]+\.png$/i.test(text) && !text.startsWith("//") && !text.split("/").includes("..")
    && !/[\\\p{Cc}]/u.test(text) && new TextEncoder().encode(text).length <= 4096;
}
