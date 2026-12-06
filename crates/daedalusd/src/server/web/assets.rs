// Each listed name supplies both its URL and its compile-time source path.
macro_rules! embedded_assets {
    ($path:expr, scripts: [$($script:literal,)*], icons: [$($icon:literal,)*]) => {
        match $path {
            "/" => Some(("text/html; charset=utf-8", include_bytes!("index.html"))),
            "/workbench.css" => Some(("text/css; charset=utf-8", include_bytes!("workbench.css"))),
            "/workbench-agent-board.css" => Some((
                "text/css; charset=utf-8",
                include_bytes!("workbench-agent-board.css"),
            )),
            "/daedalus.png" => Some((
                "image/png",
                include_bytes!("../../../../../packaging/daedalus.png"),
            )),
            "/favicon.svg" => Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../../../../../packaging/daedalus.svg"),
            )),
            $(concat!("/", $script) => Some((
                "text/javascript; charset=utf-8",
                include_bytes!($script),
            )),)*
            $(concat!("/workbench-icons/", $icon) => Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!(concat!("../../../../../assets/workbench-icons/", $icon)),
            )),)*
            _ => None,
        }
    };
}

pub(super) fn find(path: &str) -> Option<(&'static str, &'static [u8])> {
    embedded_assets!(path, scripts: [
        "workbench-agent-board.js",
        "workbench-agent-plans.js",
        "workbench-browser-preferences.js",
        "workbench-client-local.js",
        "workbench-coordination.js",
        "workbench-diagnostics-report.js",
        "workbench-diagnostics.js",
        "workbench-dialogs.js",
        "workbench-entry.js",
        "workbench-image-preview.js",
        "workbench-json.js",
        "workbench-pickers.js",
        "workbench-settings.js",
        "workbench-setup.js",
        "workbench-split-layout.js",
        "workbench-terminal-find.js",
        "workbench-terminal-input.js",
        "workbench-terminal-links.js",
        "workbench-terminal-render.js",
        "workbench-terminal-state.js",
        "workbench-ui.js",
        "workbench-widget-editor.js",
        "workbench-widget-surfaces.js",
        "workbench-widget-template-library.js",
        "workbench-workspace-tools.js",
        "workbench.js",
    ], icons: [
        "activity.svg",
        "add.svg",
        "agent-agy.svg",
        "agent-claude.svg",
        "agent-codex.svg",
        "agent-shell.svg",
        "board.svg",
        "branch.svg",
        "check.svg",
        "chevron-down.svg",
        "chevron-left.svg",
        "chevron-right.svg",
        "chevron-up.svg",
        "clipboard.svg",
        "close.svg",
        "command-search.svg",
        "copy.svg",
        "edit.svg",
        "focus.svg",
        "folder.svg",
        "forward.svg",
        "history.svg",
        "image.svg",
        "inbox.svg",
        "interrupt.svg",
        "launch.svg",
        "live-output.svg",
        "moon.svg",
        "output.svg",
        "participants.svg",
        "pin.svg",
        "refresh.svg",
        "save.svg",
        "search.svg",
        "settings.svg",
        "sharing.svg",
        "split.svg",
        "sun.svg",
        "take-size.svg",
        "tasks.svg",
        "terminal-actions.svg",
        "warning.svg",
    ])
}
