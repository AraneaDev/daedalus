//! The Linux coverage job provides Xvfb, software Vulkan, Python Xlib and AT-SPI.
//! The run gets a private D-Bus session so the accessibility tree is exercised the
//! same way on every machine, whatever bus the developer's desktop happens to have.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "run through scripts/check-test-quality.sh with the Linux desktop dependencies"]
fn first_launch_install_and_reconnect() {
    run_desktop_script("workbench.py");
}

#[test]
#[ignore = "requires the Linux desktop dependencies and Zenity"]
fn native_client_local_approval_uses_clipboard_pickers_and_openers() {
    run_desktop_script("workbench_local_actions.py");
}

fn run_desktop_script(name: &str) {
    let ui = Path::new(env!("CARGO_BIN_EXE_daedalus-ui"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/tests")
        .join(name);
    let python =
        std::env::var_os("DAEDALUS_TEST_PYTHON").unwrap_or_else(|| "/usr/bin/python3".into());
    let status = Command::new("xvfb-run")
        .args(["-a", "-s", "-screen 0 1440x900x24 -nolisten tcp"])
        .args(["dbus-run-session", "--"])
        .arg(python)
        .arg("-B")
        .arg(script)
        .arg(ui.parent().unwrap())
        .status()
        .expect("launch the Linux desktop test under D-Bus and Xvfb");
    assert!(status.success(), "desktop test exited with {status}");
}
