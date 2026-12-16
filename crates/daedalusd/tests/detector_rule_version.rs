use std::{fs, process::Command};

#[test]
fn detector_rule_version_saved_screen_uses_verified_cache_without_feed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(
        path.join("providers.pub"),
        include_str!("../../../scripts/tests/fixtures/providers.pub"),
    )
    .unwrap();
    fs::write(
        path.join("providers.cache.json"),
        include_str!("../../../scripts/tests/fixtures/providers.feed.json"),
    )
    .unwrap();
    let capture = path.join("capture.txt");
    fs::write(&capture, b"private: \x1b[32mApprove deployment?\x1b[0m").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_daedalusd"));
    command
        .env("DAEDALUS_CONFIG", path.join("config.toml"))
        .arg("--explain-screen")
        .arg(&capture)
        .args(["--explain-provider", "demo", "--secret-argument"]);
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let evidence = String::from_utf8(output.stdout).unwrap();
    assert!(evidence.contains("provider=custom source=signed-cache version=7 rule=1"));
    assert!(evidence.contains("region=tail[9..28] state=WaitingForApproval"));
    assert!(
        !evidence.contains("private")
            && !evidence.contains("secret")
            && !evidence.contains("Approve")
    );

    fs::write(&capture, vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let oversized = command.output().unwrap();
    assert!(!oversized.status.success());
    assert!(String::from_utf8_lossy(&oversized.stderr).contains("exceeds 1 MiB"));
}
