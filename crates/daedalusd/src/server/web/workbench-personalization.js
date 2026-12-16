import { byId, element, labeledInput, on, setValue, storageGet, valueOf } from "./workbench-ui.js";

const key = "daedalus.browser.personal-terminal";
const navigation = {};
for (const action of ["Focus", "Swap"]) {
  for (const direction of ["Left", "Right", "Up", "Down"]) {
    navigation[action.toLowerCase() + direction] = action + " " + direction.toLowerCase() + " (optional)";
  }
}
const labels = {
  ...navigation,
  commands: "Command palette", find: "Find", close: "Close terminal",
  zoom: "Focus or split (optional)", actions: "Terminal actions (optional)",
};
const defaults = {
  height: 1, width: 1, scroll: 1, sound: "ping", palette: null,
  keys: { ...Object.fromEntries(Object.keys(navigation).map((name) => [name, ""])), commands: "k", find: "f", close: "x", zoom: "", actions: "" },
};
export let personal = defaults;

function validate(draft) {
  for (const [field, label, min, max] of [
    ["height", "Line height", 0.8, 2], ["width", "Cell width", 0.8, 2], ["scroll", "Scroll speed", 0.25, 8],
  ]) {
    if (!Number.isFinite(draft[field]) || draft[field] < min || draft[field] > max) {
      throw new Error(label + " must be between " + min + " and " + max + ".");
    }
  }
  if (!["ping", "alert", "silent"].includes(draft.sound)) throw new Error("Choose a notification sound.");
  if (draft.palette !== null && (!Array.isArray(draft.palette) || draft.palette.length !== 16 ||
      !draft.palette.every((value) => typeof value === "string" && /^#[a-fA-F0-9]{6}$/.test(value)))) {
    throw new Error("Enter exactly 16 #RRGGBB colors or leave the palette empty.");
  }
  const shortcuts = new Map();
  for (const [name, label] of Object.entries(labels)) {
    const letter = draft.keys[name];
    if (!defaults.keys[name] && letter === "") continue;
    if (typeof letter !== "string" || !/^[a-z]$/.test(letter)) throw new Error("Enter one letter for " + label + ".");
    if ("cvqw".includes(letter)) throw new Error(letter.toUpperCase() + " is reserved.");
    if (shortcuts.has(letter)) throw new Error(label + " conflicts with " + shortcuts.get(letter) + ".");
    shortcuts.set(letter, label);
  }
  return draft;
}

export function startPersonalization({ scheduleResize, setTheme }) {
  for (const [name, label] of Object.entries(labels)) {
    const field = element("div");
    field.className = "settings-field";
    const input = element("input");
    input.autocomplete = "off";
    labeledInput(field, label, "personal-key-" + name, input);
    byId("personal-bindings").append(field);
  }
  function display() {
    for (const field of ["height", "width", "scroll", "sound"]) setValue("personal-" + field, personal[field]);
    for (const name of Object.keys(labels)) setValue("personal-key-" + name, personal.keys[name].toUpperCase());
    setValue("personal-palette", personal.palette?.join(" ") ?? "");
    const style = document.documentElement.style;
    style.setProperty("--terminal-line", 1.35 * personal.height);
    style.setProperty("--terminal-width", personal.width);
    const shortcut = personal.keys.commands.toUpperCase();
    const alternative = shortcut === "K" ? "" : " Control+Shift+" + shortcut + " Meta+Shift+" + shortcut;
    byId("open-commands").setAttribute("aria-keyshortcuts", "Control+K Meta+K" + alternative);
    setTheme(valueOf("preference-theme") || "system");
    scheduleResize();
  }
  const status = byId("personal-status");
  function save(draft) {
    try {
      validate(draft);
      localStorage.setItem(key, JSON.stringify(draft));
      personal = draft;
      display();
      status.textContent = "Terminal preferences saved in this browser.";
    } catch (error) {
      status.textContent = error.message;
    }
    status.scrollIntoView({ block: "nearest" });
  }
  on("personal-terminal", "submit", (event) => {
    event.preventDefault();
    const palette = valueOf("personal-palette").trim();
    save({
      height: byId("personal-height").valueAsNumber, width: byId("personal-width").valueAsNumber,
      scroll: byId("personal-scroll").valueAsNumber, sound: valueOf("personal-sound"),
      palette: palette ? palette.split(/\s+/) : null,
      keys: Object.fromEntries(Object.keys(labels).map((name) => [name, valueOf("personal-key-" + name).trim().toLowerCase()])),
    });
  });
  on("personal-reset", "click", () => save(defaults));
  const stored = storageGet(localStorage, key);
  if (stored) {
    try {
      const draft = JSON.parse(stored);
      personal = validate({ ...draft, keys: { ...defaults.keys, ...draft.keys } });
    }
    catch { status.textContent = "Stored terminal preferences are invalid. Using defaults."; }
  }
  display();
}

let audio;
export function playAlert() {
  if (personal.sound === "silent" || !navigator.userActivation?.hasBeenActive || !window.AudioContext) return false;
  try {
    audio ??= new AudioContext();
    if (audio.state !== "running") return false;
    const tone = audio.createOscillator();
    const gain = audio.createGain();
    const now = audio.currentTime;
    const alert = personal.sound === "alert";
    tone.frequency.value = alert ? 440 : 880;
    if (alert) tone.frequency.setValueAtTime(660, now + 0.09);
    gain.gain.setValueAtTime(0.08, now);
    gain.gain.exponentialRampToValueAtTime(0.001, now + 0.25);
    tone.connect(gain).connect(audio.destination);
    tone.start(now);
    tone.stop(now + 0.25);
    return true;
  } catch { return false; }
}
