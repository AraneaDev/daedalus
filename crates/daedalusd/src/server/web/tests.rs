use super::*;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use hyper::Request;
use tempfile::TempDir;

#[tokio::test]
async fn browser_guard_and_api_use_the_same_action_result() {
    let directory = TempDir::new().unwrap();
    let (events, _) = tokio::sync::broadcast::channel(8);
    let registry = Registry::new_with_state_store(
        Supervisor::with_mode(if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        }),
        ShellIntegration::prepare(directory.path()).unwrap(),
        events,
        None,
    );
    let workspace = registry
        .create_workspace(
            "Browser test".into(),
            directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap();
    let mut renamed = registry.workbench(workspace.id).await.unwrap().document;
    renamed.name = "Renamed workbench".into();
    registry
        .update_workbench(workspace.id, None, renamed)
        .await
        .unwrap();
    assert_eq!(
        registry.workspace_action_index().await,
        [(workspace.id, "Renamed workbench".into())]
    );
    let request = ActionRequest::WorkspaceState {
        workspace_id: workspace.id,
    };
    let router = Routes {
        registry: Arc::new(registry),
        host: "127.0.0.1:44000".into(),
        origin: "http://127.0.0.1:44000".into(),
        token: "unit-token".into(),
        credentials: Arc::new(Credentials::default()),
        actions: Arc::new(Semaphore::new(MAX_ACTIONS as usize)),
    };
    let body = serde_json::to_vec(&request).unwrap();
    let make_request = |host, origin: Option<&str>, token| {
        let mut builder = Request::post("/api/v1/actions/workspace.state")
            .header(header::HOST, host)
            .header(header::AUTHORIZATION, token)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        builder.body(Full::new(Bytes::from(body.clone()))).unwrap()
    };

    for (host, origin, token, status) in [
        (
            "example.test",
            None,
            "Bearer unit-token",
            StatusCode::MISDIRECTED_REQUEST,
        ),
        (
            "127.0.0.1:44000",
            Some("https://example.test"),
            "Bearer unit-token",
            StatusCode::FORBIDDEN,
        ),
        (
            "127.0.0.1:44000",
            None,
            "Bearer wrong",
            StatusCode::UNAUTHORIZED,
        ),
    ] {
        assert_eq!(
            router
                .handle(make_request(host, origin, token))
                .await
                .status(),
            status
        );
    }
    let valid = router
        .handle(make_request("127.0.0.1:44000", None, "Bearer unit-token"))
        .await;
    assert_eq!(valid.status(), StatusCode::OK);
    let actual: Value =
        serde_json::from_slice(&valid.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let expected = router.registry.execute_action(request).await.unwrap();
    assert_eq!(actual["result"]["name"], "Renamed workbench");
    assert_eq!(actual, json!({"result": expected}));
}

#[tokio::test]
async fn v2_gateway_reconciles_retries_and_attributes_legacy_and_typed_writes_once() {
    use daedalus_proto::ClientMessage;
    use daedalus_proto::actions_v2::{ActionReply, EventPage};

    let directory = TempDir::new().unwrap();
    let (events, _) = tokio::sync::broadcast::channel(8);
    let registry = Arc::new(Registry::new_with_state_store(
        Supervisor::with_mode(if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        }),
        ShellIntegration::prepare(directory.path()).unwrap(),
        events,
        None,
    ));
    let mut credentials = Credentials::shared(Some("shared-secret".into()));
    credentials
        .configure_roles(
            Some("human-secret".into()),
            Some("automation-secret".into()),
        )
        .unwrap();
    let router = Routes {
        registry,
        host: "127.0.0.1:44000".into(),
        origin: "http://127.0.0.1:44000".into(),
        token: "workbench-token".into(),
        credentials: Arc::new(credentials),
        actions: Arc::new(Semaphore::new(MAX_ACTIONS as usize)),
    };
    let start = router.registry.action_events_v2(None).await.cursor;
    let request = ActionCall {
        session_id: Some(Uuid::new_v4()),
        request_id: Some(Uuid::new_v4()),
        request: V2Request::CreateManualWorkspace {
            name: "Reviewed workspace".into(),
            root_dir: directory.path().to_path_buf(),
        },
    };
    let post = || {
        Request::post("/api/v2/actions/workspace.create_manual")
            .header(header::HOST, &router.host)
            .header(header::AUTHORIZATION, "Bearer human-secret")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(
                serde_json::to_vec(&request).unwrap(),
            )))
            .unwrap()
    };
    let (first, retry) = tokio::join!(router.handle(post()), router.handle(post()));
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(retry.status(), StatusCode::OK);
    let first: ActionReply =
        serde_json::from_slice(&first.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let retry: ActionReply =
        serde_json::from_slice(&retry.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(first, retry);
    let workspace = router.registry.list_workspaces().await;
    assert_eq!(workspace.len(), 1);
    let workspace_id = workspace[0].id;

    let legacy = super::super::dispatch_request(
        &router.registry,
        &super::super::Subscription::default(),
        ClientMessage::CloseWorkspace {
            id: workspace_id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
        },
        ActionOrigin::AutomationAuthenticated,
    )
    .await
    .unwrap();
    assert_eq!(legacy, daedalus_proto::ResponsePayload::Ok);

    let read = Request::get(format!(
        "/api/v2/events?epoch={}&after={}",
        start.epoch, start.sequence
    ))
    .header(header::HOST, &router.host)
    .header(header::AUTHORIZATION, "Bearer shared-secret")
    .body(Full::new(Bytes::new()))
    .unwrap();
    let response = router.handle(read).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let page: EventPage = serde_json::from_slice(&body).unwrap();
    assert_eq!(page.events.len(), 2);
    assert_eq!(page.events[0].origin, ActionOrigin::HumanAuthenticated);
    assert_eq!(page.events[1].origin, ActionOrigin::AutomationAuthenticated);
    assert_eq!(page.events[0].action, "workspace.create_manual");
    assert_eq!(page.events[1].action, "workspace.close");
    assert_eq!(page.events[0].cursor, first.cursor);
    assert_eq!(page.events[1].workspace_id, Some(workspace_id));
    let serialized = String::from_utf8(body.to_vec()).unwrap();
    assert!(!serialized.contains("secret"));
    assert!(!serialized.contains("Reviewed workspace"));
    assert!(!serialized.contains(&directory.path().display().to_string()));
    assert!(router.registry.list_workspaces().await.is_empty());
}

#[tokio::test]
async fn v2_http_and_legacy_ipc_apply_the_same_settings_transition() {
    use daedalus_proto::actions_v2::ActionValue;
    use daedalus_proto::{ClientMessage, ResponsePayload};
    let directory = TempDir::new().unwrap();
    let (events, _) = tokio::sync::broadcast::channel(8);
    let registry = Arc::new(Registry::new_with_state_store(
        Supervisor::with_mode(if cfg!(windows) {
            IsolationMode::WindowsProcessTree
        } else {
            IsolationMode::PgidFallback
        }),
        ShellIntegration::prepare(directory.path()).unwrap(),
        events,
        None,
    ));
    let http_workspace = registry
        .create_workspace(
            "Fixture".into(),
            directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let ipc_workspace = registry
        .create_workspace(
            "Fixture".into(),
            directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let router = Routes {
        registry,
        host: "127.0.0.1:44000".into(),
        origin: "http://127.0.0.1:44000".into(),
        token: "workbench-token".into(),
        credentials: Arc::new(Credentials::default()),
        actions: Arc::new(Semaphore::new(MAX_ACTIONS as usize)),
    };
    let cursor = router.registry.action_cursor().await;
    let mut document = router
        .registry
        .workbench(http_workspace)
        .await
        .unwrap()
        .document;
    document.name = "Reviewed settings".into();
    document.layout.split_view = true;
    let request = V2Request::UpdateSettings {
        workspace_id: http_workspace,
        revision: 0,
        document: document.clone(),
        scope: None,
    };
    let post = || {
        let call = ActionCall {
            request_id: Some(Uuid::new_v4()),
            session_id: None,
            request: request.clone(),
        };
        Request::post("/api/v2/actions/settings.update")
            .header(header::HOST, &router.host)
            .header(header::AUTHORIZATION, "Bearer workbench-token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(serde_json::to_vec(&call).unwrap())))
            .unwrap()
    };
    let response = router.handle(post()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let first: daedalus_proto::actions_v2::ActionReply =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let legacy = super::super::dispatch_request(
        &router.registry,
        &super::super::Subscription::default(),
        ClientMessage::UpdateWorkbench {
            workspace_id: ipc_workspace,
            revision: 0,
            document,
            layout_only: false,
            edit: None,
        },
        ActionOrigin::DaemonRpc,
    )
    .await
    .unwrap();
    assert_eq!(first.result, ActionValue::from(legacy));
    assert_eq!(
        router.registry.workbench(ipc_workspace).await.unwrap(),
        router.registry.workbench(http_workspace).await.unwrap()
    );

    let stale = router.handle(post()).await;
    assert_eq!(stale.status(), StatusCode::OK);
    let stale: daedalus_proto::actions_v2::ActionReply =
        serde_json::from_slice(&stale.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(matches!(stale.result, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::WorkbenchConflict(state) if state.revision == 1)));
    let events = router.registry.action_events_v2(Some(cursor)).await.events;
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.action == "settings.update"));
    assert_eq!(events[0].workspace_id, Some(http_workspace));
    assert_eq!(events[1].workspace_id, Some(ipc_workspace));
}
