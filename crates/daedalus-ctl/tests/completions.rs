use std::process::Command;

#[test]
fn completions_include_nested_commands_offline() {
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let output = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
            .args(["--host", "missing-profile", "completions", shell])
            .env("DAEDALUS_AUTH_TOKEN", "private-test-value")
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {:?}", output.stderr);
        let script = String::from_utf8(output.stdout).unwrap();
        for token in ["daedalus-ctl", "pane", "spawn", "bracketed-paste"] {
            assert!(script.contains(token), "{shell} missing {token}");
        }
        assert!(!script.contains("private-test-value"));
    }
}

#[cfg(unix)]
#[test]
fn bash_completes_nested_pane_commands() {
    let script = tempfile::NamedTempFile::new().unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_daedalus-ctl"))
        .args(["completions", "bash"])
        .stdout(script.reopen().unwrap())
        .status()
        .unwrap();
    assert!(generated.success());
    let output = Command::new("bash")
        .args([
            "--noprofile",
            "--norc",
            "-c",
            r#"
            source "$1" || exit 1
            COMP_WORDS=(daedalus-ctl pane spa)
            COMP_CWORD=2
            read -ra spec <<< "$(complete -p daedalus-ctl)"
            for ((i=0; i<${#spec[@]}; i++)); do
                if [[ ${spec[i]} == -F ]]; then
                    "${spec[i+1]}" daedalus-ctl spa pane
                    printf '%s' "${COMPREPLY[@]}"
                    exit
                fi
            done
            exit 1
        "#,
            "bash",
        ])
        .arg(script.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"spawn");
}
