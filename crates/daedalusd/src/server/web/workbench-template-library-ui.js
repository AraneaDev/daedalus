import { readTomlFile } from "./workbench-client-local.js";
import { stringifyWorkbenchJson } from "./workbench-json.js";
import {
  browserSettings, captureSettingsSection, openWidgetEditor, settingsStatus, widgetOperation,
} from "./workbench-settings.js";
import { button, byId, downloadToml, element, on, stableList } from "./workbench-ui.js";
import {
  currentLibraryConnection, libraryConnectionIsCurrent, readLibrary, updateLibrary,
} from "./workbench-widget-template-library.js";
import { actionRpc, inDialog } from "./workbench.js";

async function refreshLibrary() {
  const isCurrent = captureSettingsSection();
  const connection = currentLibraryConnection();
  try {
    if (await readLibrary(connection) && isCurrent() && libraryConnectionIsCurrent(connection)) renderLibrary();
  } catch (error) {
    if (isCurrent() && libraryConnectionIsCurrent(connection)) settingsStatus(error.message);
  }
}
function templateAction(key, label, run, action, icon, compactLabel = null) {
  const control = button(label, run, action, icon);
  control.dataset.focusKey = key;
  if (compactLabel) {
    const full = element("span", label);
    full.className = "template-action-full";
    const short = element("span", compactLabel);
    short.className = "template-action-short";
    short.setAttribute("aria-hidden", "true");
    control.setAttribute("aria-label", label);
    control.replaceChildren(full, short);
  }
  return control;
}

function renderLibrary() {
  const parent = byId("template-settings-list");
  const picker = byId("template-settings-picker");
  const templatesTab = byId("settings-sections").querySelector('[data-settings-section="templates"]');
  const connection = currentLibraryConnection();
  const templates = connection.library?.templates ?? [];
  const template = templates.find(({ id }) => id === browserSettings.templateSelection) ?? templates[0];
  const choices = templates.map(({ id, name }) => [id, name]);
  picker.hidden = !template;
  stableList(picker, stringifyWorkbenchJson(choices), () => choices.map(([id, name]) => {
    const choice = button(name, () => {
      browserSettings.templateSelection = id;
      renderLibrary();
    });
    choice.dataset.focusKey = id;
    choice.setAttribute("aria-controls", parent.id);
    choice.title = id;
    return choice;
  }), "button", templatesTab);
  for (const choice of picker.children) {
    if (choice.dataset.focusKey === template?.id) choice.setAttribute("aria-current", "true");
    else choice.removeAttribute("aria-current");
  }
  if (!template) {
    const message = connection.library ? "No widget templates are available." : "Loading widget templates…";
    stableList(parent, message, () => [element("p", message)], "button", templatesTab);
    return;
  }
  browserSettings.templateSelection = template.id;
  const canInstantiate = Boolean(browserSettings.workspace && browserSettings.baseline);
  const signature = stringifyWorkbenchJson([connection.epoch, connection.library.revision, template, browserSettings.workspace, canInstantiate]);
  stableList(parent, signature, () => {
    const controls = element("div");
    controls.className = "template-management";
    controls.setAttribute("role", "group");
    controls.setAttribute("aria-label", "Manage template");
    controls.dataset.focusGroup = template.id;
    const instantiate = templateAction("use", "Use template", (event) => widgetOperation("widget.create", {
      widget: { id: crypto.randomUUID(), name: template.name, pinned: false, template: template.id },
    }, event.currentTarget, "Template added to the workspace."), "widget.create", "add");
    instantiate.disabled = !canInstantiate;
    controls.append(
      instantiate,
      templateAction("edit", "Edit template", () => openWidgetEditor("template", template), "widget.template.update", "edit"),
      templateAction("export", "Export template TOML", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const text = await actionRpc("widget.template.encode", { template }, "WorkbenchToml");
        downloadToml(text, "daedalus-widget-template.toml");
      }), "widget.template.encode", "sharing", "Export TOML"),
      templateAction("remove", "Remove template", (event) => void inDialog("settings", "settings-status", event.currentTarget, async () => {
        const library = connection.library;
        const templates = library.templates.filter(({ id }) => id !== template.id);
        const { conflict } = await updateLibrary(connection, library.revision, templates,
          "The daemon reconnected. Review the current template library before removing a template.");
        renderLibrary();
        settingsStatus(conflict ? "The library changed. Review current templates before removing one." : "Template removed.");
      }), "widget.template.update", "close", "Remove"),
    );
    return [controls];
  }, "button", templatesTab);
}
on("new-template", "click", () => {
  void inDialog("settings", "settings-status", null, () => openWidgetEditor("template"));
});
on("template-file", "change", () => { byId("template-import-status").textContent = ""; });
on("template-import-form", "submit", (event) => {
  event.preventDefault();
  const input = byId("template-file");
  const selected = input.files?.[0];
  const currentSection = captureSettingsSection();
  const isCurrent = () => currentSection() && input.files?.[0] === selected;
  const notice = byId("template-import-status");
  void inDialog("settings", notice.id, event.submitter, async () => {
    try {
      const text = await readTomlFile(input, "Choose a template file first.");
      if (!isCurrent()) return;
      const template = await actionRpc("widget.template.decode", { text }, "WidgetTemplate");
      await openWidgetEditor("template", template, template.definition, isCurrent);
    } catch (error) {
      if (isCurrent()) throw error;
    }
  }).then(() => {
    const focused = document.activeElement;
    if (isCurrent() && notice.textContent && (focused === document.body || notice.closest("form").contains(focused))) {
      notice.scrollIntoView({ block: "nearest" });
    }
  });
});

export { refreshLibrary, renderLibrary };
