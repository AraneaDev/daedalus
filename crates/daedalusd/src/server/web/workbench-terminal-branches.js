// Branch drawing characters occupy one terminal cell. Check the actual font
// stack once per style. A .notdef square can have exactly the right advance.
let probe;
const coverage = new Map();
function fitsCell(text, flags) {
  const measure = document.getElementById("terminal-measure");
  const family = getComputedStyle(measure).fontFamily;
  const font = (flags.has("ITALIC") ? "italic " : "") + (flags.has("BOLD") ? "bold " : "") + "32px " + family;
  if (!coverage.has(font)) {
    if (coverage.size >= 4) coverage.clear();
    coverage.set(font, new Map());
  }
  const glyphs = coverage.get(font);
  if (glyphs.has(text)) return glyphs.get(text);
  // A disabled canvas or blocked pixel readback must never stop row rendering.
  if (probe === null) return false;
  try {
    if (!probe) {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 64;
      probe = canvas.getContext("2d", { willReadFrequently: true });
    }
    if (!probe) return false;
    probe.font = font;
    const pixels = (char) => {
      probe.clearRect(0, 0, 64, 64);
      probe.fillText(char, 8, 44);
      return probe.getImageData(0, 0, 64, 64).data;
    };
    const width = probe.measureText(text).width;
    const missing = pixels("\uffff");
    glyphs.set(text, Math.abs(width - probe.measureText("0").width) < 0.001 &&
      pixels(text).some((value, i) => value && value !== missing[i]));
  } catch {
    probe = null;
    return false;
  }
  return glyphs.get(text);
}

// Continue strokes beyond the 10 by 22 viewBox. The SVG clips to its cell
// after rasterization so fractional edge pixels stay filled at a join.
const segments = {
  h: "M-2 11H12", v: "M5 -2V24",
  1: "M5 24V16A5 5 0 0 1 10 11H12", 2: "M5 24V16A5 5 0 0 0 0 11H-2",
  3: "M5 -2V6A5 5 0 0 0 10 11H12", 4: "M5 -2V6A5 5 0 0 1 0 11H-2",
  r: "M8.4 11H12", l: "M-2 11H1.6", u: "M5 -2V7.6", d: "M5 14.4V24",
};
const paths = [
  "h", "v", "h", "h", "v", "v", "1", "2", "3", "4", "v3", "v1", "31", "v4", "v2", "42",
  "h2", "h1", "12", "h4", "h3", "34", "v43", "v21", "h24", "h31", "v41", "v32", "h41", "h32",
];
const arms = ["", "r", "l", "lr", "d", "u", "ud", "rd", "ld", "ur", "ul", "udr", "udl", "dlr", "ulr", "udlr"];

export function drawBranch(part, run) {
  part.classList.add("branch-cell");
  part.style.setProperty("--branch-col", run.col);
  if (fitsCell(run.text, run.flags)) return;
  const index = run.text.charCodeAt(0) - 0xf5d0;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 10 22");
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(svg.namespaceURI, "path");
  const code = paths[index] ?? arms[(index - 30) >> 1];
  let d = Array.from(code, (key) => segments[key]).join("");
  if (index >= 30) d += "M1.6 11a3.4 3.4 0 1 0 6.8 0a3.4 3.4 0 1 0 -6.8 0Z";
  path.setAttribute("d", d);
  path.setAttribute("stroke", "currentColor");
  path.setAttribute("stroke-width", "1.5");
  path.setAttribute("fill", index >= 30 && index % 2 === 0 ? "currentColor" : "none");
  if (index >= 2 && index <= 5) {
    const direction = ["right", "left", "bottom", "top"][index - 2];
    svg.style.maskImage = "linear-gradient(to " + direction + ", black, transparent)";
  }
  svg.append(path);
  part.classList.add("terminal-branch");
  part.append(svg);
}
