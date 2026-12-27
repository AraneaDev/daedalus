# Local plugins

The desktop can run a WebAssembly plugin for the current app session. You choose
two files on your computer. Each plugin can display a number in the sidebar, run
one action and bind one shortcut. These permissions apply across workspaces in
this desktop instance. They leave [workspace widgets](./widgets.md) and pane
choices unchanged.

## Try the counter

From the repository root, use `wat2wasm` to compile the example.

```sh
wat2wasm examples/plugins/counter.wat -o counter.wasm
```

1. Open Commands with **Ctrl+K** (**Cmd+K** on macOS). Find **Local plugins**
   and select **Load local plugin**. Choose
   [counter.json](../../examples/plugins/counter.json) and then `counter.wasm`.
2. Reopen **Local plugins** and choose **counter**. Check the API version,
   fingerprint and ID. All three permissions start off.
3. Choose **Allow panel** to see **0 · Teller · counter** in the sidebar.
   Choose **Allow action** and **Allow shortcut**. Use the arrow keys to move
   between rows and Enter to select one.
4. Choose **Run · Verhoog · counter**. The value becomes 1. Press **Ctrl+Alt+I**
   with the palette closed to reach 2.
5. Return to the plugin to revoke any permission. Revoking the action also
   revokes its shortcut. **Disable** removes the instance. **Reload** asks for
   both files again and requires the same ID. Disabling an instance cancels
   a pending load or reload for that ID.

Loading the same ID successfully replaces the running instance, even when the
files are identical. Its state and permissions start fresh. The fingerprint is
the first 16 hexadecimal digits of SHA-256 over the manifest followed by the
module, each prefixed with its length as an unsigned 64-bit big-endian integer.
It identifies file contents and provides no publisher authentication.

## API 1

Use the [example module](../../examples/plugins/counter.wat) as a starting point.
The JSON manifest has exactly five fields. Set `api` to 1. Use 1–64 ASCII bytes
for `id`, beginning with a letter or digit and continuing with letters, digits,
dots, underscores or hyphens. Supply `panel`, `action` and `shortcut` as nonempty
plain labels of up to 128 UTF-8 bytes each. A shortcut must be `Ctrl+Alt+`
followed by one ASCII letter. Another plugin cannot claim an assigned shortcut.

Export `on_event(i32) -> i32`. On event 0, request each desired registration
through the optional imports below. Each takes no arguments and returns 0 for
success or 1 for denial. Event 1 invokes the registered action. Return the
current panel value on either event.

| Import in `dd_v1` | Required permission |
| --- | --- |
| `register_panel` | Panel |
| `register_action` | Action |
| `register_shortcut` | Shortcut and action |

The desktop checks permissions when queuing work, running it and publishing
results. Revocation discards stale results. Private guest state may already have
changed. The desktop stops a plugin on a trap or execution limit. Check **Local
plugins** for its status and reload it explicitly.

## Limits

Up to 16 plugins can be loaded. Use regular files up to 4 KiB for the manifest
and 1 MiB for the binary. The runtime permits one guest linear memory of up to
1 MiB and one table of up to 4,096 elements. Each worker accepts up to 16
outstanding events, including unread replies. Each event gets 100,000 fuel
units. Initial lazy translation counts against the first call’s budget.

Plugins run in the desktop process on separate workers. The linear memory limit
covers guest linear memory only. Compilation and host resources consume additional
memory. The runtime disallows start functions and exposes no WASI, filesystem,
network, terminal input or daemon commands.
