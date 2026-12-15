import { startLabels } from "./workbench-labels.js";
import { startPersonalization } from "./workbench-personalization.js";
import { byId, on, setValue, storageGet, storageSet, valueOf } from "./workbench-ui.js";

function readBrowserPreference(key, fallback) {
  return storageGet(localStorage, "daedalus.browser." + key) ?? fallback;
}
function writeBrowserPreference(key, value) {
  storageSet(localStorage, "daedalus.browser." + key, value);
}
function displayBrowserFont(size) {
  setValue("preference-font", size);
  setValue("preference-font-value", size);
  document.documentElement.style.setProperty("--terminal-font-size", size + "px");
}
function syncBrowserPreferences() {
  const font = byId("preference-font");
  const storedFont = readBrowserPreference("terminal-font", font.defaultValue);
  const number = Number(storedFont);
  const size = storedFont.trim() && Number.isFinite(number)
    ? Math.max(Number(font.min), Math.min(Number(font.max), number)) : Number(font.defaultValue);
  const theme = storageGet(localStorage, "daedalus.theme") || "system";
  setValue("preference-theme", theme);
  setValue("preference-agent", readBrowserPreference("default-agent", "shell"));
  displayBrowserFont(size);
  byId("preference-details").checked = readBrowserPreference("open-details", "false") === "true";
  byId("preference-activity").checked = readBrowserPreference("open-activity", "false") === "true";
  byId("workspace-details").open = byId("preference-details").checked;
  byId("activity").open = byId("preference-activity").checked;
}

function startBrowserPreferences({ setTheme, scheduleResize }) {
  function saveBrowserFont(size) {
    writeBrowserPreference("terminal-font", String(size));
    displayBrowserFont(size);
    scheduleResize();
  }
  function saveExactBrowserFont(input) {
    if (input.reportValidity()) saveBrowserFont(input.valueAsNumber);
  }

  syncBrowserPreferences();
  startLabels();
  startPersonalization({ setTheme, scheduleResize });
  on("preference-theme", "change", () => setTheme(valueOf("preference-theme")));
  on("preference-agent", "change", () => writeBrowserPreference("default-agent", valueOf("preference-agent")));
  on("preference-font", "input", ({ currentTarget }) => saveBrowserFont(currentTarget.valueAsNumber));
  on("preference-font-value", "change", ({ currentTarget }) => saveExactBrowserFont(currentTarget));
  on("preference-font-value", "keydown", (event) => {
    if (event.key !== "Enter" || event.isComposing) return;
    event.preventDefault();
    saveExactBrowserFont(event.currentTarget);
  });
  on("preference-details", "change", () => {
    writeBrowserPreference("open-details", String(byId("preference-details").checked));
    syncBrowserPreferences();
  });
  on("preference-activity", "change", () => {
    writeBrowserPreference("open-activity", String(byId("preference-activity").checked));
    syncBrowserPreferences();
  });
}

export { readBrowserPreference, startBrowserPreferences, syncBrowserPreferences, writeBrowserPreference };
