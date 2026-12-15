use super::*;
use daedalus_proto::actions_v2::RecoveryState;

pub(super) async fn restart(daemon: TypedFixture) -> TypedFixture {
    drop(daemon.client);
    daemon.shutdown.send(()).unwrap();
    daemon.task.await.unwrap().unwrap();
    let mut next = TypedFixture::bind_at(daemon.directory, None, None, None).await;
    next.evidence_scenario = daemon.evidence_scenario;
    next
}

async fn recovery(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> RecoveryState {
    let ActionValue::Recovery(state) = daemon
        .action(Action::RecoveryList { workspace_id })
        .await
        .unwrap()
    else {
        panic!("expected a recovery snapshot");
    };
    state
}

#[tokio::test]
async fn typed_recovery_opens_only_the_chosen_shell_once() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_recovery_opens_only_the_chosen_shell_once");
    let workspace_id = daemon.workspace().await;
    assert!(!recovery(&mut daemon, workspace_id).await.history_enabled);
    assert_eq!(
        daemon
            .rpc(Action::RecoveryHistory {
                workspace_id,
                enabled: true
            })
            .await,
        Reply::Ok
    );
    let agent = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let service = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    let closed = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    assert_eq!(
        daemon.rpc(Action::ClosePane { pane_id: closed }).await,
        Reply::Ok
    );
    let mut daemon = restart(daemon).await;
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let saved = recovery(&mut daemon, workspace_id).await;
    assert!(saved.history_enabled);
    assert_eq!(
        saved.entries.iter().map(|e| e.pane_id).collect::<Vec<_>>(),
        [agent, service]
    );
    assert!(
        saved
            .entries
            .iter()
            .all(|e| e.available && e.resume.is_none())
    );
    let open = |resume| Action::RecoveryOpen {
        workspace_id,
        pane_id: agent,
        resume,
        cols: 80,
        rows: 24,
    };
    assert!(daemon.action(open(true)).await.is_err());
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: Some(daemon.session),
        request: open(false),
    };
    let reply = daemon.call(call.clone()).await.unwrap();
    assert_eq!(daemon.call(call).await.unwrap(), reply);
    let ActionValue::Rpc(value) = reply.result else {
        panic!("expected a shell");
    };
    let pane = spawned(*value);
    assert_ne!(pane.id, agent);
    assert_eq!(pane.role, PaneRole::Agent);
    assert_eq!(pane.workspace_id, workspace_id);
    assert!(daemon.action(open(false)).await.is_err());
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 1);
    assert_eq!(
        daemon.rpc(Action::RecoveryClear { workspace_id }).await,
        Reply::Ok
    );
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, service);
    assert!(remaining.entries[0].history.is_empty());
    let discard = Action::RecoveryDiscard {
        workspace_id,
        pane_id: service,
    };
    assert_eq!(daemon.rpc(discard.clone()).await, Reply::Ok);
    assert!(daemon.action(discard).await.is_err());
    assert_eq!(
        daemon
            .rpc(Action::RecoveryHistory {
                workspace_id,
                enabled: false
            })
            .await,
        Reply::Ok
    );
    let mut daemon = restart(daemon).await;
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert!(!remaining.history_enabled);
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, pane.id);
    assert!(remaining.entries[0].history.is_empty());
    daemon.finish().await;
}

#[tokio::test]
async fn automated_callers_cannot_discover_or_act_on_private_recovery_entries() {
    let mut daemon =
        TypedFixture::bind(Some("shared-fixture"), None, Some("automation-fixture")).await;
    daemon
        .wire(ClientMessage::Authenticate {
            token: "automation-fixture".into(),
        })
        .await
        .unwrap();
    let workspace_id = WorkspaceId::new();
    let pane_id = daedalus_proto::PaneId::new();
    for request in [
        Action::RecoveryList { workspace_id },
        Action::RecoveryHistory {
            workspace_id,
            enabled: true,
        },
        Action::RecoveryClear { workspace_id },
        Action::RecoveryDiscard {
            workspace_id,
            pane_id,
        },
        Action::RecoveryGroup {
            workspace_id,
            selected: vec![pane_id],
            cols: 80,
            rows: 24,
        },
        Action::RecoveryOpen {
            workspace_id,
            pane_id,
            resume: true,
            cols: 80,
            rows: 24,
        },
    ] {
        let id = request.id();
        assert!(
            matches!(
                daemon.action(request).await,
                Err(ProtoError::Unauthorized(_))
            ),
            "{id}"
        );
    }
    daemon.finish().await;
}

#[tokio::test]
async fn typed_recovery_group_opens_only_selected_shells() {
    let mut daemon = TypedFixture::start().await;
    daemon.evidence_scenario = Some("typed_recovery_group_opens_only_selected_shells");
    let workspace_id = daemon.workspace().await;
    let agent = daemon.spawn(workspace_id, PaneRole::Agent).await.id;
    let service = daemon.spawn(workspace_id, PaneRole::Service).await.id;
    let runner = daemon.spawn(workspace_id, PaneRole::Runner).await.id;
    let mut daemon = restart(daemon).await;
    let group = |selected| Action::RecoveryGroup {
        workspace_id,
        selected,
        cols: 80,
        rows: 24,
    };
    assert!(daemon.action(group(vec![agent, agent])).await.is_err());
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let ActionValue::Recovered(results) = daemon.action(group(vec![service, agent])).await.unwrap()
    else {
        panic!("expected per-pane results")
    };
    assert_eq!(
        results.iter().map(|r| r.pane_id).collect::<Vec<_>>(),
        [service, agent]
    );
    assert!(
        results
            .iter()
            .all(|r| r.pane.is_some() && r.error.is_none())
    );
    let remaining = recovery(&mut daemon, workspace_id).await;
    assert_eq!(remaining.entries.len(), 1);
    assert_eq!(remaining.entries[0].pane_id, runner);
    daemon.finish().await;
}
