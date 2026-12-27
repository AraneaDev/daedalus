use sha2::{Digest, Sha256};
use std::process::Command;
use uuid::Uuid;

#[test]
fn inbox_credential_outputs_a_private_token_and_a_separate_policy_entry() {
    let dir = tempfile::tempdir().unwrap();
    let issue = || {
        let out = Command::new(env!("CARGO_BIN_EXE_daedalusd"))
            .arg("--new-inbox-credential")
            .env("DAEDALUS_SOCKET", dir.path().join("unused"))
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let credential = reply["credential"].as_str().unwrap();
        let key = Uuid::parse_str(credential.strip_prefix("dinbox.").unwrap()).unwrap();
        assert_eq!(key.get_version_num(), 4);
        let policy = reply["policy"].as_object().unwrap();
        assert_eq!(policy.len(), 1);
        let (user, digest) = policy.iter().next().unwrap();
        let user = Uuid::parse_str(user).unwrap();
        assert_ne!(user, key);
        let hex = digest.as_str().unwrap();
        assert_eq!(hex.len(), 64);
        assert_eq!(hex, hex.to_ascii_lowercase());
        for (i, byte) in Sha256::digest(credential.as_bytes()).iter().enumerate() {
            assert_eq!(
                u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap(),
                *byte
            );
        }
        (key, user)
    };
    let (a, u) = issue();
    let (b, v) = issue();
    assert_ne!(a, b);
    assert_ne!(u, v);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
