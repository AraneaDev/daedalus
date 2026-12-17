//! The Linux coverage job provides Xvfb, software Vulkan, Python Xlib and AT-SPI.
//! The run gets a private D-Bus session so the accessibility tree is exercised the
//! same way on every machine, whatever bus the developer's desktop happens to have.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
#[ignore = "run through scripts/check-test-quality.sh with the Linux desktop dependencies"]
fn first_launch_install_and_reconnect() {
    run_desktop_script("workbench.py", None);
}

#[test]
#[ignore = "requires the Linux desktop dependencies and Zenity"]
fn native_client_local_approval_uses_clipboard_pickers_and_openers() {
    // Use the same native GTK chooser whether this host runs a desktop portal
    // or provides Zenity as the fallback. Keep AT-SPI available on the test bus.
    let session = tempfile::tempdir().expect("create picker test bus directory");
    fs::copy(
        "/usr/share/dbus-1/services/org.a11y.Bus.service",
        session.path().join("org.a11y.Bus.service"),
    )
    .expect("fixture requires the Linux AT-SPI service");
    let config = session.path().join("bus.conf");
    fs::write(
        &config,
        format!(
            r#"<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <servicedir>{}</servicedir>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>"#,
            session.path().display(),
        ),
    )
    .expect("write picker test bus configuration");
    run_desktop_script("workbench_local_actions.py", Some(&config));
}

fn run_desktop_script(name: &str, bus_config: Option<&Path>) {
    let ui = Path::new(env!("CARGO_BIN_EXE_daedalus-ui"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/tests")
        .join(name);
    let python =
        std::env::var_os("DAEDALUS_TEST_PYTHON").unwrap_or_else(|| "/usr/bin/python3".into());
    let mut command = Command::new("xvfb-run");
    let screen = if std::env::var_os("DAEDALUS_DOCS_CAPTURE_DIR").is_some() {
        "-screen 0 2560x1440x24 -nolisten tcp"
    } else {
        "-screen 0 1440x900x24 -nolisten tcp"
    };
    command.args(["-a", "-s", screen, "dbus-run-session"]);
    if let Some(config) = bus_config {
        let mut argument = std::ffi::OsString::from("--config-file=");
        argument.push(config);
        // AT-SPI persists its enabled flag through GSettings. The isolated
        // bus has no dconf service and needs no persistent desktop settings.
        command.arg(argument).env("GSETTINGS_BACKEND", "memory");
    }
    // Keep bus diagnostics out of the test result lines consumed by the parity check.
    let output = command
        .arg("--")
        .arg(python)
        .arg("-B")
        .arg(script)
        .arg(ui.parent().unwrap())
        .output()
        .expect("launch the Linux desktop test under D-Bus and Xvfb");
    assert!(
        output.status.success(),
        "desktop test exited with {}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
