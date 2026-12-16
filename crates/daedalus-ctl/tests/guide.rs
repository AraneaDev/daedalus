#[test]
fn agent_guide_is_versioned_and_available_offline() {
    let dir = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .current_dir(dir.path())
        .env("DAEDALUS_SOCKET", dir.path().join("missing"))
        .arg("--skill")
        .output()
        .unwrap();
    assert!(output.status.success());
    let guide = String::from_utf8(output.stdout).unwrap();
    assert!(guide.starts_with(concat!("# Daedalus ", env!("CARGO_PKG_VERSION"))));
    assert!(guide.contains("dae next --wait 30"));
}
