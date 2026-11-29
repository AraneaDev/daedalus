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
