# Widgets and sharing

For a session-only desktop extension with its own panel, action and keyboard shortcut,
see [Local plugins](./plugins.md). Loading one leaves your workspace widgets in place.

## Pane summaries

The focused Agent view shows service and runner summaries below the terminal. By default,
Split view gives the Service and Runner separate panes. You can
[customize both side panels](./workspaces.md#choose-what-runs-in-each-side-panel).
Terminal tabs show session names and available status
indicators. On desktop, select a summary to open its terminal. When Cargo reports a diagnostic,
**View failure** in the desktop summary reveals it while keeping the Agent selected.

Add the **Cargo Test** or **Cargo Check** templates in **Settings → Custom widgets** to run
Cargo from the bottom bar. Use **Unpin** to hide a widget from the bar. To save an editable
runner command in the pane launcher, open **Settings → Launch presets** and choose **+ Command**.

Configure project widget defaults in the daemon checkout’s `.daedalus.toml`. For example:

```toml
[runner]
command = ["cargo", "test", "--workspace"]

[runner.widget]
preset = "cargo-test"
label = "Workspace tests"
show_duration = true
show_warnings = false

[service.widget]
preset = "service"
label = "Development server"
```

Use `cargo-check` for compiler progress and warnings, or `command` for generic command status.
Direct Cargo test and check manifest commands select their preset automatically. Cargo suite
summaries accumulate across crates. Final status follows command completion. The `service` preset
includes an observed workspace port when available. Choose `command` for process status alone.

Open **Settings → Pane widgets** to add or remove a service or runner widget, choose presets,
and set labels. **Show duration** and **Show warnings** offer **Project default**, **Show**, and
**Hide** in both apps. On desktop, Left and Right step through the values while a closed picker
has focus. Choose **Save widgets** on desktop or **Save** in the browser to save the overrides
for this workspace. Older daemons use local settings. Default values and blank labels inherit
the project configuration.
Removing a widget leaves its terminal running.
For Cargo workspaces, the workbench footer shows **Cargo Test** and **Cargo Check**
alongside pinned widgets. Use the shortcut controls on **Pane widgets** to show or hide
each action for the workspace. On current daemons, both apps use the same Cargo command
and save these preferences to the workspace.
When an agent asks for input, its workspace is highlighted in amber with a **Needs reply** badge.

![Desktop Pane widgets settings with Cargo shortcuts and the Service widget controls](../screenshots/desktop-pane-widgets.png)

## Create custom widgets

Open **Workspace settings → Templates** and choose **Use template** to add a library template
as an unpinned widget. You can edit or pin it under **Custom widgets**. Use **New template** or
**Edit template** to change the library. In the browser, use **Select TOML file** to pick an
import file. **Review template file** opens the definition in the editor for review before you
choose **Save template**. **Export template TOML** saves a copy of the selected definition.
In narrow windows, these actions are labeled **Review file** and **Export TOML**.

![Browser Templates library with the Git Worktree template selected](../screenshots/browser-widget-templates.png)

![Browser New template editor on its Definition screen](../screenshots/browser-template-editor.png)

Open **Settings → Custom widgets → New widget** to start from a blank widget or an
editable template. Select a template and choose **Load template** to copy its definition
into the draft. To unlink the current template and keep your draft, select **No template**
and choose **Load template**. The built-in templates include Git Worktree, Cargo Test,
Cargo Check, Clippy, Dev Server, Docker Compose, and Custom Status. In **Source type**,
choose **Command** to configure an executable and arguments, or **Published status** to
read a status key. Use **Preview widget** to check the result before saving. When the daemon
reports output keys, choose a key for the bar or details. Open **Advanced field selectors**
to enter a key manually, including when a daemon has no key list.
In **Custom widgets**, scroll through the saved widgets or use **Tab** to move between them.
The widget report shows the reading, when the client last read it, and its actions.
Open **Manage** for editing, duplication, pinning, ordering, template creation, and removal.
Use **Move earlier** or **Move later** to change its position in the list and, when pinned, on
the bottom bar. **Remove widget** removes it from the workspace.

When a widget or template draft has unsaved changes, **Back to Settings** and **Escape**
ask whether to leave. Choose **Keep editing** to return to the draft or **Discard draft**
to return to the widget or template list.

Use **On click** in the widget editor to choose between opening details and running
an action directly from the bottom bar. When a button widget has a report, use its
**Details** icon beside the primary action to read it. On desktop, select **View widget details**
in **Custom widgets** to see status, readings, and actions. The browser shows the result below
the widget picker. Expand **Other declared actions** there to see additional actions. The Cargo
Test and Cargo Check templates start a runner terminal when clicked.
Drag the scrollbar, use the mouse wheel, or press **Page Up** and **Page Down** to
move through a widget report, including wrapped lines in long readings. **Home**
and **End** jump to the first and last readings. **Refresh** keeps the recorded
result visible until the refresh finishes.
An action on the bottom bar shows a short status notice or opens **Widget output** for a
detailed result, such as a Git patch. Long lines wrap, and the result status stays
visible as you scroll. Press **Home** or **End** to jump to the beginning or end of
the output. In **Custom widgets**, action results appear in the widget details.

Under **Appearance**, choose a **Badge**, a **Button**, or an **LED** with
a status light and label. The LED uses the widget's current status and theme colors.
Use **Tab** to move between appearance groups and the arrow keys to select within a group.
Choose the click action separately. **Save as template** saves the style, sources, and
actions together for reuse.

In **Elements**, choose an entry under **Go to element** and press **Go** to jump to it.
Use **Show selected element** for a focused view, or **Show all elements** to browse the
list. At narrower widths, use **Show preview** to inspect the result and **Show elements**
to return to the selected element.
Use **Element type** to change an entry in place. Switching between **Counter** and
**Progress** keeps its source, field, and label. For a button, choose an **Action** by
name or enter its **Action ID**.

Set an icon, a `#RRGGBB` accent, density, preferred width, surface, or status presentation.
The appearance editor shows a local sample as you edit. **Preview widget** evaluates live data
and shows the current status and readings before you save the widget. Preview again after editing
the draft to check the new definition.
A preferred width is measured in logical pixels and can shrink with the bottom bar. **Automatic**
leaves the background clear except for a subtle tint on standalone button widgets. **Flat**
also leaves standalone buttons clear. **Outline** draws an accent border.
Status presentation applies to all pinned widgets. A composed row shows the widget's status
automatically when it has no Status element. Standalone widgets keep the widget name or primary
action visible as status changes. Status lights use the theme's status colors and keep their text
available to assistive technology in light-only mode. In narrow widgets, Warning and Error take
priority over the longer status message.

Use **Elements** in the widget editor to build an ordered row. Add the type you need.
In the focused element view, use **Previous element** and **Next element** to move
the selection. Choose **Show all elements** to scroll through the full list.

| Element | What it shows |
| --- | --- |
| Label | Text you supply |
| Status | A light and the widget's current status |
| Counter | A value from a widget source, with an optional label |
| Progress | A source value against a positive maximum |
| Button | A named action you can run directly |

The bottom bar keeps pinned widgets in one row, including on phones. A compact shortcut
keeps the widget icon and status visible when its elements need more room. Choose that
shortcut or **More widgets** to see readings and run actions in **Custom widgets**. Actions
that still fit can run directly from the footer.

![Browser Workbench with the Release checklist and other pinned widgets in its footer](../screenshots/browser-widget-footer.png)

![Browser Custom widgets settings with saved widgets and actions for the selected widget](../screenshots/browser-custom-widgets.png)

Templates store the row in `display.elements`. The report lists each counter and
progress reading, including unavailable readings.
Each button in the row runs its named action. Clicking the rest of the widget opens its details.

Under **Advanced**, edit structured fields for multiple sources, highlight rules, icons, and
actions. Choose **Edit full definition** to work in one JSON document. Use **Apply draft** to
bring JSON changes into the widget editor, or **Discard JSON** to return without applying them.
Choose **Save widget** to save the applied draft. Set `display.style` to `badge`, `button`,
or `led` and `display.primary_action` to a named action ID. Set `run_in_runner` on a
command action to run its arguments in a terminal.

![Worktree widget open on the Definition page of the desktop editor](../screenshots/widget-editor.png)

Commands run from the workspace directory on the daemon host. Configure a refresh
interval or use manual refresh. Advanced definitions also support refreshing when a
runner finishes. Available command outputs include exit status, matching text, JSON
fields, and a full widget result. Use `DAEDALUS_WORKSPACE_DIR` and
`DAEDALUS_GIT_BRANCH` in scripts to access workspace context.

For JSON command output, use selectors such as `json:/latency/p95` for a nested value
or `json:/latency.p95` for a literal dotted key. Dotted selectors still work when they
identify one value. In the bar and detail field controls, quote a selector that includes
a comma, as in `main:"json:/names/last,first"`.

## Share a workspace

Use **Import / export** in the custom widget settings to share one template or the
full workspace. A workspace file includes its layout, launch assignments, and the
widget definitions it uses. Commit it as `.daedalus-workspace.toml` to offer the
setup and future updates to teammates. Preview an import before applying it. Repo
updates retain local changes and offer a choice when the same field changed on
both sides. Live terminals stay open.

![Browser workspace sharing with a local TOML file selected for import](../screenshots/browser-sharing.png)

The CLI, desktop, and browser save workbench changes through the daemon. Reopening the UI
or restarting the daemon restores settings for saved workspace registrations.
Explicitly closing a workspace removes the registration. Export its configuration
first if you want to use it after registering that directory again. Save the
portable copy outside the worktree if you plan to remove the worktree.

```sh
daedalus-ctl workspace export --workspace ORIGINAL_ID --file /path/to/workbench-backup.toml
daedalus-ctl workspace import --workspace NEW_ID --file /path/to/workbench-backup.toml --dry-run --json
daedalus-ctl workspace import --workspace NEW_ID --file /path/to/workbench-backup.toml
```

These commands use the workspace for the current directory unless you supply a
workspace ID or directory.

```sh
daedalus-ctl widget template list
daedalus-ctl widget create branch --template git-worktree
daedalus-ctl widget edit branch --style led
daedalus-ctl widget show branch
daedalus-ctl widget template export git-worktree --file worktree-widget.toml
daedalus-ctl workspace export --file .daedalus-workspace.toml
daedalus-ctl workspace import --repo --dry-run --json
daedalus-ctl workspace import --repo --new /path/to/checkout
daedalus-ctl workspace update --dry-run --json
```

Use `widget preview --file worktree-widget.toml` to test a definition, and
`workspace configure --edit` to edit the complete setup in your terminal editor.
Both `widget create` and `widget edit` accept `--style badge|button|led`.
Use `--elements` with a JSON array to set the ordered row from the CLI. Use `[]` to
clear it. Counter and progress elements use the widget's source and field IDs, and
button elements use its action IDs. Set `max` to the value at full completion for a progress bar.
Progress readings can be whole numbers or decimals. The bar stops at zero or `max` for readings
outside that range, while the text shows the reported value. Blank or invalid decimal readings
display as unavailable.

```sh
daedalus-ctl widget edit demo-runner --elements \
  '[{"kind":"status"},{"kind":"counter","source":"runner","field":"passed","label":"Passed"},{"kind":"button","action":"run-tests"}]'
```

## Configure widgets from an agent

`widget show --effective` returns the instance's name, pin state, position, template,
workspace revision, and full definition, including settings inherited from a template.
`widget configure --patch` accepts a JSON object from a file or from stdin with `--patch -`.
Omitted keys keep their current values. Objects merge by key and arrays are replaced as a whole.
The patch can set `name`, `pinned`, one-based `order`, `template`, and any part of `definition`,
including sources, refresh policies, rules, actions, elements, and appearance.

```sh
daedalus-ctl widget show demo-runner --effective
daedalus-ctl widget configure demo-runner --patch - --dry-run --json <<'JSON'
{
  "definition": {
    "display": {
      "appearance": {
        "accent": "#818CF8",
        "width": 720,
        "density": "compact",
        "surface": "outline",
        "status": "light_and_text"
      }
    }
  }
}
JSON
```

Drop `--dry-run` to apply the same patch. Add `--create` to allow creating a missing widget,
or `--expect-revision REVISION` to reject changes made against an older workspace revision.
The daemon validates the preview without saving or running widget sources. A `null`
definition restores inheritance for a widget with a template. A `null` template detaches it.
Use `workspace import --file PATH --dry-run --json` to preview a full workspace configuration
that also includes layout and pane assignments.

## Try the repository examples

The project's [Daedalus manifest](https://github.com/AraneaDev/daedalus/blob/master/.daedalus.toml)
defines a **Runner** for the workspace's Cargo tests and a **Service** for a Python 3 demo server.
The server listens on `127.0.0.1:18765` and serves the
[public example directory](https://github.com/AraneaDev/daedalus/blob/master/examples/workbench/public/).
Open this checkout in Daedalus to use the pane commands.

Add the
[Runner button](https://github.com/AraneaDev/daedalus/blob/master/examples/workbench/runner-button.toml)
and
[Service LED](https://github.com/AraneaDev/daedalus/blob/master/examples/workbench/service-led.toml)
with these commands from the checkout.

```sh
daedalus-ctl widget create demo-runner --dir . --file examples/workbench/runner-button.toml
daedalus-ctl widget create demo-service --dir . --file examples/workbench/service-led.toml
```

The Runner widget puts **Run tests** next to its status and test counts. The Service LED reports
when the daemon observes the demo port. To reuse either template in the desktop editor, open
**Settings → Custom widgets → Import / export** and choose **Import widget template**.
From the CLI, use `widget template import --file PATH` to add it to the library.

To start the demo server from the CLI in an existing workspace, get its UUID from
`daedalus-ctl workspace list` and pass it to `pane spawn`.

```sh
daedalus-ctl pane spawn WORKSPACE_UUID --role service -- \
  python3 -m http.server 18765 --bind 127.0.0.1 --directory examples/workbench/public
```

## External status in the sidebar

Register a provider and choose its sidebar rows in the workspace root's `.daedalus.toml`.
For example, this CI provider shows build and test results independently.

```toml
[[status_providers]]
id = "ci"
statuses = ["build", "test"]

[[sidebar_widgets]]
title = "Checks"
provider = "ci"
statuses = ["build", "test"]
```

Publish to a row using the provider ID and status key joined by a dot. Clearing a result returns
that row to **No report**. A plain external badge can still be published without a declaration.
Open **Workspace details** in the rail to see the workspace’s reported checks.

```sh
daedalus-ctl status publish --source ci.build --dir . --level ok --label "Passed"
daedalus-ctl status publish --source ci.test --dir . --level error --label "2 failed"
daedalus-ctl status clear ci.test --dir .
```
