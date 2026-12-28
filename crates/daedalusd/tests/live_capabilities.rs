#[test]
fn handoff_full_screen_reports_supported_limits_or_requires_restart() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_daedalusd"))
        .arg("--live-capabilities")
        .output()
        .unwrap();
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["version"], env!("CARGO_PKG_VERSION"));
    let limits: daedalusd::supervisor::LiveCapabilities =
        serde_json::from_slice(&output.stdout).unwrap();
    if cfg!(any(target_os = "linux", target_os = "macos", windows)) {
        assert_eq!(
            (limits.protocol, limits.max_sessions, limits.batch_size),
            (3, 64, 16)
        );
        assert_eq!(limits.negotiate(limits, 17).unwrap(), 16);
    } else {
        assert_eq!(
            (limits.protocol, limits.max_sessions, limits.batch_size),
            (0, 0, 0)
        );
        assert!(limits.negotiate(limits, 1).is_err());
    }
}
