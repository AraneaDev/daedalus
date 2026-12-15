use super::*;
use crate::persistence::StateStore;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use daedalus_proto::PaneRole;
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use uuid::Uuid;

fn registry(root: &Path) -> Registry {
    Registry::new_with_state_store(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(root).unwrap(),
        tokio::sync::broadcast::channel(64).0,
        Some(StateStore::new(root.join("private/state.json"))),
    )
}

async fn exercise(provider: &str, record: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let program = root.join(provider);
    fs::write(
        &program,
        r#"#!/bin/sh
if [ "$#" = 0 ]; then
    echo "$DAEDALUS_SESSION_TOKEN" > token
    echo private-output
else
    echo "$@" > argv
    echo live-output
    /bin/cat > input
fi
exec /bin/cat
"#,
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        root.join(".daedalus.toml"),
        format!("[env]\nPATH = {:?}\n", root),
    )
    .unwrap();
    let first = registry(root);
    let id = first
        .create_workspace_with_mode("fixture".into(), root.into(), Default::default(), true)
        .await
        .unwrap()
        .id;
    if record {
        first.recovery_history(id, Some(true)).await.unwrap();
    }
    let pane = first
        .spawn_pane(
            id,
            PaneRole::Agent,
            Some(vec![program.display().to_string()]),
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("token").exists()
            || first
                .get_pane(pane)
                .await
                .unwrap()
                .activity()
                .await
                .unwrap()
                .last_output
                .is_none()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let token = fs::read_to_string(root.join("token")).unwrap();
    let token = token.trim();
    let session = Uuid::new_v4();
    let report = |target, source, token: &str, session: &str| {
        serde_json::json!({
            "kind":"agent_session", "workspace_id":id, "pane_id":target, "provider":source,
            "token":token, "session_id":session, "argv":["unexpected"]
        })
        .to_string()
    };
    let foreign = if provider == "codex" {
        "claude"
    } else {
        "codex"
    };
    for invalid in [
        report(pane, foreign, token, &session.to_string()),
        report(PaneId::new(), provider, token, &session.to_string()),
        report(
            pane,
            provider,
            &Uuid::new_v4().to_string(),
            &session.to_string(),
        ),
        report(pane, provider, token, &format!("{session};other")),
    ] {
        process_line(invalid.as_bytes(), &first).await;
        assert!(
            !fs::read_to_string(root.join("private/state.json"))
                .unwrap()
                .contains(&session.to_string())
        );
    }
    process_line(
        report(pane, provider, token, &session.to_string()).as_bytes(),
        &first,
    )
    .await;
    process_line(
        report(pane, foreign, token, &Uuid::new_v4().to_string()).as_bytes(),
        &first,
    )
    .await;
    first.close_all().await;
    let file = fs::read_to_string(root.join("private/state.json")).unwrap();
    assert_eq!(file.contains("private-output"), record);
    assert!(!token.is_empty() && !file.contains(token));
    for generation in fs::read_dir(root.join("private/state.json.layouts")).unwrap() {
        assert!(
            !fs::read_to_string(generation.unwrap().path())
                .unwrap()
                .contains("private-output")
        );
    }
    let second = registry(root);
    second.restore_persisted_workspaces().await.unwrap();
    let entry = second.recovery_list(id).await.unwrap().entries.remove(0);
    assert!(entry.resume.unwrap().ends_with(&session.to_string()));
    assert!(!root.join("argv").exists());
    let live = second.recovery_open(id, pane, true, 80, 24).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !root.join("input").exists()
            || second
                .get_pane(live.id)
                .await
                .unwrap()
                .activity()
                .await
                .unwrap()
                .last_output
                .is_none()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    second.refresh_recovery().await;
    let verb = if provider == "codex" {
        "resume"
    } else {
        "--resume"
    };
    assert_eq!(
        fs::read_to_string(root.join("argv")).unwrap().trim(),
        format!("{verb} {session}")
    );
    let state = second.recovery_list(id).await.unwrap();
    assert!(state.entries.is_empty());
    let reopened = state.reopened.unwrap();
    assert_eq!(
        reopened.get(&live.id.to_string()).map(String::as_str),
        record.then_some("private-output")
    );
    assert_eq!(fs::metadata(root.join("input")).unwrap().len(), 0);
    second.recovery_history(id, None).await.unwrap();
    second.refresh_recovery().await;
    assert!(
        second
            .recovery_list(id)
            .await
            .unwrap()
            .reopened
            .unwrap()
            .is_empty()
    );
    second.close_all().await;
    let file = fs::read_to_string(root.join("private/state.json")).unwrap();
    assert!(!file.contains("private-output") && !file.contains("live-output"));
}

#[tokio::test]
async fn phase_08_resume_foreign_provider() {
    exercise("codex", false).await;
}

#[tokio::test]
async fn phase_08_history_clear_reopened() {
    exercise("claude", true).await;
}
