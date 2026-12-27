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
        &super::super::subscription::Subscription::default(),
        ClientMessage::CloseWorkspace {
            id: workspace_id,
            compose_down: false,
            remove_worktree: false,
            force_remove_worktree: false,
            remove_clean_team_worktrees: false,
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
    use daedalus_proto::workbench::{PaneWidgets, WidgetDefinition, WidgetTemplate};
    use daedalus_proto::{ClientMessage, ResponsePayload};
    let workbench = LiveWorkbench::start().await;
    let registry = &workbench.routes.registry;
    let http_workspace = registry
        .create_workspace(
            "Fixture".into(),
            workbench.directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let ipc_workspace = registry
        .create_workspace(
            "Fixture".into(),
            workbench.directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let cursor = registry.action_cursor().await;
    let mut document = registry.workbench(http_workspace).await.unwrap().document;
    document.name = "Reviewed settings".into();
    document.layout.split_view = true;
    document.pane_widgets = Some(PaneWidgets::default());
    document.templates.push(WidgetTemplate {
        id: "fixture".into(),
        name: "Fixture widget".into(),
        definition: WidgetDefinition::default(),
    });
    let request = V2Request::UpdateSettings {
        workspace_id: http_workspace,
        revision: 0,
        document: document.clone(),
        scope: None,
    };
    let call = || ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: request.clone(),
    };
    let first: daedalus_proto::actions_v2::ActionReply =
        json_ok(workbench.call(&call(), &workbench.bearer).await);
    let legacy = super::super::dispatch_request(
        registry,
        &super::super::subscription::Subscription::default(),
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
        registry.workbench(ipc_workspace).await.unwrap(),
        registry.workbench(http_workspace).await.unwrap()
    );

    let stale: daedalus_proto::actions_v2::ActionReply =
        json_ok(workbench.call(&call(), &workbench.bearer).await);
    assert!(matches!(stale.result, ActionValue::Rpc(reply)
        if matches!(reply.as_ref(), ResponsePayload::WorkbenchConflict(state) if state.revision == 1)));
    let events = registry.action_events_v2(Some(cursor)).await.events;
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| event.action == "settings.update"));
    assert_eq!(events[0].workspace_id, Some(http_workspace));
    assert_eq!(events[1].workspace_id, Some(ipc_workspace));
    workbench.stop().await;
}

struct LiveWorkbench {
    directory: TempDir,
    routes: Arc<Routes>,
    address: std::net::SocketAddr,
    bearer: String,
    output_schemas: std::collections::HashMap<String, Value>,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl LiveWorkbench {
    async fn start() -> Self {
        Self::start_with_store(TempDir::new().unwrap(), None).await
    }

    async fn start_with_store(
        directory: TempDir,
        store: Option<crate::persistence::StateStore>,
    ) -> Self {
        let (events, _) = tokio::sync::broadcast::channel(8);
        let registry = Arc::new(Registry::new_with_state_store(
            Supervisor::with_mode(if cfg!(windows) {
                IsolationMode::WindowsProcessTree
            } else {
                IsolationMode::PgidFallback
            }),
            ShellIntegration::prepare(directory.path()).unwrap(),
            events,
            store,
        ));
        let _ = registry.restore_persisted_workspaces().await;
        let mut credentials = Credentials::shared(Some("shared-key".into()));
        credentials
            .configure_roles(Some("human-key".into()), Some("automation-key".into()))
            .unwrap();
        let listener = WebListener::bind(0, registry, Arc::new(credentials))
            .await
            .unwrap();
        let launch_url = listener.launch_url();
        let (origin, token) = launch_url.split_once("/#").unwrap();
        let address = origin.strip_prefix("http://").unwrap().parse().unwrap();
        let bearer = format!("Bearer {token}");
        let routes = Arc::clone(&listener.routes);
        let (shutdown, done) = watch::channel(false);
        let task = tokio::spawn(listener.serve(done));
        let mut workbench = Self {
            directory,
            routes,
            address,
            bearer,
            output_schemas: Default::default(),
            shutdown,
            task,
        };
        let catalog: Value = json_ok(workbench.get("/api/v2/actions").await);
        let entries: Vec<daedalus_proto::actions::ActionDefinition> =
            serde_json::from_value(catalog["actions"].clone()).unwrap();
        workbench.output_schemas = entries
            .into_iter()
            .map(|entry| (entry.id, entry.output_schema))
            .collect();
        workbench
    }

    async fn stop(self) {
        self.shutdown.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Response<String> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let mut stream = tokio::net::TcpStream::connect(self.address).await.unwrap();
        let host = self.address.to_string();
        let mut wire = format!(
            "{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n",
            body.len()
        );
        if !headers.iter().any(|(name, _)| *name == "Host") {
            wire.push_str(&format!("Host: {host}\r\n"));
        }
        for (name, value) in headers {
            wire.push_str(&format!("{name}: {value}\r\n"));
        }
        wire.push_str("\r\n");
        stream.write_all(wire.as_bytes()).await.unwrap();
        stream.write_all(body.as_bytes()).await.unwrap();
        tokio::time::timeout(Duration::from_secs(8), async {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let status = line.split_whitespace().nth(1).unwrap();
            let mut reply =
                Response::builder().status(StatusCode::from_bytes(status.as_bytes()).unwrap());
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                let (name, value) = line.split_once(':').unwrap();
                reply = reply.header(name, value.trim());
            }
            let length = reply.headers_ref().unwrap()[header::CONTENT_LENGTH]
                .to_str()
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).await.unwrap();
            reply.body(String::from_utf8(body).unwrap()).unwrap()
        })
        .await
        .unwrap()
    }

    async fn get(&self, path: &str) -> Response<String> {
        self.request("GET", path, &[("Authorization", &self.bearer)], "")
            .await
    }

    async fn call(&self, call: &ActionCall, bearer: &str) -> Response<String> {
        let id = call.request.id();
        let reply = self
            .request(
                "POST",
                &format!("/api/v2/actions/{id}"),
                &[
                    ("Authorization", bearer),
                    ("Content-Type", "application/json"),
                ],
                &serde_json::to_string(call).unwrap(),
            )
            .await;
        if reply.status() == StatusCode::OK {
            let value = serde_json::from_str(reply.body()).unwrap();
            assert!(
                daedalus_proto::actions_v2::reply_matches_schema(&self.output_schemas[id], &value),
                "{id} returned a successful reply outside its published schema: {value}"
            );
        }
        reply
    }
}

fn json_ok<T: serde::de::DeserializeOwned>(reply: Response<String>) -> T {
    assert_eq!(reply.status(), StatusCode::OK, "{}", reply.body());
    assert_eq!(reply.headers()[header::CONTENT_TYPE], "application/json");
    serde_json::from_str(reply.body()).unwrap()
}

fn assert_http_error(reply: Response<String>, status: StatusCode, code: &str) {
    assert_eq!(reply.status(), status, "{}", reply.body());
    assert_eq!(reply.headers()[header::CONTENT_TYPE], "application/json");
    let body: Value = serde_json::from_str(reply.body()).unwrap();
    assert_eq!(body["error"]["code"], code);
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty())
    );
    assert!(body.get("result").is_none());
}

#[tokio::test]
async fn published_catalog_describes_live_workbench_replies() {
    let web = LiveWorkbench::start().await;
    let root_dir = web.directory.path().to_path_buf();
    let workspace_id = web
        .routes
        .registry
        .create_workspace(
            "Schema fixture".into(),
            root_dir.clone(),
            Default::default(),
        )
        .await
        .unwrap()
        .id;
    let session_id = Some(Uuid::new_v4());
    for request in [
        V2Request::WorkspaceList {},
        V2Request::WorkspaceState { workspace_id },
        V2Request::RecoveryList { workspace_id },
        V2Request::InspectWorkspace { workspace_id },
        V2Request::InspectSession {},
        V2Request::GetSettings { workspace_id },
        V2Request::WidgetPreview {
            workspace_id,
            name: "Widget preview".into(),
            definition: Default::default(),
        },
        V2Request::AgentBoard { workspace_id },
        V2Request::AgentPlanGet { workspace_id },
        V2Request::ReadActivity {
            workspace_id,
            after: None,
        },
        V2Request::InspectSetup {
            root_dir,
            executables: vec![],
        },
    ] {
        let call = ActionCall {
            session_id,
            request_id: None,
            request,
        };
        let result = web.call(&call, &web.bearer).await;
        assert_eq!(
            result.status(),
            StatusCode::OK,
            "{}: {}",
            call.request.id(),
            result.body()
        );
    }
    #[cfg(unix)]
    {
        image::RgbaImage::new(200, 100)
            .save(web.directory.path().join("preview.png"))
            .unwrap();
        let call = ActionCall {
            session_id,
            request_id: None,
            request: V2Request::PreviewImage {
                workspace_id,
                path: "preview.png".into(),
            },
        };
        let reply: daedalus_proto::actions_v2::ActionReply =
            json_ok(web.call(&call, &web.bearer).await);
        let daedalus_proto::actions_v2::ActionValue::Rpc(payload) = reply.result else {
            panic!("expected image preview reply");
        };
        let daedalus_proto::ResponsePayload::ImagePreview(image) = *payload else {
            panic!("expected image preview payload");
        };
        assert!(image.valid());
        assert_eq!((image.width, image.height), (192, 96));
    }
    web.stop().await;
}

async fn assert_live_asset(web: &LiveWorkbench, path: &str, kind: &str) -> String {
    let reply = web.request("GET", path, &[], "").await;
    assert_eq!(reply.status(), StatusCode::OK, "{path}");
    let headers = reply.headers();
    assert_eq!(
        headers[header::CONTENT_TYPE],
        format!("{kind}; charset=utf-8"),
        "{path}"
    );
    assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{path}");
    assert_eq!(headers["x-content-type-options"], "nosniff", "{path}");
    assert_eq!(headers["referrer-policy"], "no-referrer", "{path}");
    let policy = headers["content-security-policy"].to_str().unwrap();
    assert!(
        policy.contains("connect-src 'self'") && policy.contains("frame-ancestors 'none'"),
        "{path}"
    );
    assert!(!reply.body().contains(&web.bearer), "{path}");
    reply.into_body()
}

#[tokio::test]
async fn live_http_assets_and_sessions_respect_workbench_origin_and_bearer_roles() {
    use daedalus_proto::actions_v2::{ActionReply, ActionValue, SessionInspection};
    use std::{fs, path::Path};

    let web = LiveWorkbench::start().await;
    for (path, kind, marker) in [
        ("/", "text/html", "rel=\"icon\" href=\"/favicon.svg\""),
        ("/favicon.svg", "image/svg+xml", "<svg"),
        ("/workbench.css", "text/css", "--accent:"),
        ("/workbench-agent-board.css", "text/css", "#agent-board"),
    ] {
        assert!(
            assert_live_asset(&web, path, kind).await.contains(marker),
            "{path}"
        );
    }

    // Discover the source files separately from the server's embedded allowlist.
    let crate_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (directory, route_prefix, extension, kind) in [
        ("src/server/web", "/", "js", "text/javascript"),
        (
            "../../assets/workbench-icons",
            "/workbench-icons/",
            "svg",
            "image/svg+xml",
        ),
    ] {
        let mut files: Vec<_> = fs::read_dir(crate_root.join(directory))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == extension))
            .collect();
        assert!(!files.is_empty(), "{directory}");
        files.sort();
        for file in files {
            let path = format!(
                "{route_prefix}{}",
                file.file_name().unwrap().to_str().unwrap()
            );
            let body = assert_live_asset(&web, &path, kind).await;
            assert!(
                body == fs::read_to_string(file).unwrap(),
                "{path}: source differs"
            );
        }
    }

    for (headers, status, code) in [
        (
            vec![("Host", "localhost")],
            StatusCode::MISDIRECTED_REQUEST,
            "bad_host",
        ),
        (
            vec![("Origin", "https://other.test")],
            StatusCode::FORBIDDEN,
            "bad_origin",
        ),
        (vec![], StatusCode::UNAUTHORIZED, "unauthorized"),
        (
            vec![("Authorization", "Basic human-key")],
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        ),
        (
            vec![("Authorization", "Bearer wrong-key")],
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        ),
    ] {
        assert_http_error(
            web.request("GET", "/api/v2/actions", &headers, "").await,
            status,
            code,
        );
    }
    let matching_origin = web
        .request("GET", "/", &[("Origin", &web.routes.origin)], "")
        .await;
    assert_eq!(matching_origin.status(), StatusCode::OK);

    let session_id = Uuid::new_v4();
    let call = ActionCall {
        request_id: None,
        session_id: Some(session_id),
        request: V2Request::InspectSession {},
    };
    for (bearer, origin) in [
        (web.bearer.as_str(), ActionOrigin::Http),
        ("Bearer human-key", ActionOrigin::HumanAuthenticated),
        (
            "Bearer automation-key",
            ActionOrigin::AutomationAuthenticated,
        ),
        ("Bearer shared-key", ActionOrigin::DaemonRpc),
    ] {
        let reply: ActionReply = json_ok(web.call(&call, bearer).await);
        assert_eq!(
            reply.result,
            ActionValue::Session(SessionInspection {
                session_id,
                origin,
                persistence_health: Some(daedalus_proto::PersistenceHealth::NotConfigured),
            })
        );
    }
    for session_id in [None, Some(Uuid::nil())] {
        let invalid = ActionCall {
            session_id,
            ..call.clone()
        };
        assert_http_error(
            web.call(&invalid, &web.bearer).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
    }
    web.stop().await;
}

#[tokio::test]
async fn session_inspection_reports_public_persistence_health() {
    let broken = b"{invalid startup snapshot";
    for (with_store, rejected, expected) in [
        (false, false, "NotConfigured"),
        (true, false, "Durable"),
        (true, true, "TemporarySnapshotRejected"),
    ] {
        let directory = TempDir::new().unwrap();
        let snapshot = directory.path().join("state.json");
        if rejected {
            std::fs::write(&snapshot, broken).unwrap();
        }
        let store = with_store.then(|| crate::persistence::StateStore::new(snapshot.clone()));
        let web = LiveWorkbench::start_with_store(directory, store).await;
        let call = ActionCall {
            request_id: None,
            session_id: Some(Uuid::new_v4()),
            request: V2Request::InspectSession {},
        };
        let reply: serde_json::Value = json_ok(web.call(&call, &web.bearer).await);
        let session = &reply["result"]["value"];
        assert_eq!(session["persistence_health"], expected);

        if rejected {
            let create = ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: call.session_id,
                request: V2Request::CreateWorkspaceOnly {
                    name: "Temporary".into(),
                    root_dir: web.directory.path().into(),
                    env: Default::default(),
                },
            };
            let _: serde_json::Value = json_ok(web.call(&create, &web.bearer).await);
            let [workspace] = &web.routes.registry.list_workspaces().await[..] else {
                panic!("expected one temporary workspace");
            };
            let close = ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: call.session_id,
                request: V2Request::CloseWorkspace {
                    workspace_id: workspace.id,
                    compose_down: false,
                    remove_worktree: false,
                    force_remove_worktree: false,
                    remove_clean_team_worktrees: false,
                    reviewed_team_worktrees: None,
                },
            };
            let _: serde_json::Value = json_ok(web.call(&close, &web.bearer).await);
            assert!(web.routes.registry.list_workspaces().await.is_empty());
            assert_eq!(std::fs::read(snapshot).unwrap(), broken);
        }
        web.stop().await;
    }
}

#[tokio::test]
async fn live_http_workspace_routes_share_state_and_event_cursors_across_versions() {
    use daedalus_proto::ResponsePayload;
    use daedalus_proto::actions::ActionEventPage as V1Events;
    use daedalus_proto::actions_v2::{ActionReply, ActionValue, EventPage as V2Events};

    let web = LiveWorkbench::start().await;
    let empty: V1Events = json_ok(web.get("/api/v1/events").await);
    assert!(empty.events.is_empty());
    let start: V2Events = json_ok(web.get("/api/v2/events").await);
    assert_eq!(start.cursor.sequence, empty.cursor);
    let before: ActionReply = json_ok(web.get("/api/v2/workspaces").await);
    assert_eq!(before.result, ResponsePayload::Workspaces(vec![]).into());
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: V2Request::CreateManualWorkspace {
            name: "HTTP checkout".into(),
            root_dir: web.directory.path().into(),
        },
    };
    let reply: ActionReply = json_ok(web.call(&call, "Bearer human-key").await);
    let ActionValue::Rpc(created) = reply.result else {
        panic!("expected workspace creation")
    };
    let ResponsePayload::WorkspaceCreated(created) = *created else {
        panic!("unexpected creation reply")
    };
    let id = created.id;

    let legacy: Value = json_ok(web.get("/api/v1/workspaces").await);
    assert_eq!(legacy["workspaces"], json!([[id, "HTTP checkout"]]));
    let legacy: Value = json_ok(web.get(&format!("/api/v1/workspaces/{id}/state")).await);
    assert_eq!(legacy["result"]["workspace_id"], json!(id));
    assert_eq!(legacy["result"]["name"], "HTTP checkout");
    let v2: ActionReply = json_ok(web.get(&format!("/api/v2/workspaces/{id}/state")).await);
    let ActionValue::Rpc(resolved) = v2.result else {
        panic!("expected workspace state")
    };
    let ResponsePayload::WorkspaceResolved(resolved) = *resolved else {
        panic!("unexpected state reply")
    };
    assert_eq!(resolved.id, id);
    assert_eq!(resolved.name, legacy["result"]["name"].as_str().unwrap());
    assert_eq!(v2.cursor, reply.cursor);
    let listed: ActionReply = json_ok(web.get("/api/v2/workspaces").await);
    assert_eq!(
        listed.result,
        ResponsePayload::Workspaces(vec![resolved]).into()
    );

    let legacy: V1Events = json_ok(
        web.get(&format!("/api/v1/events?after={}", empty.cursor))
            .await,
    );
    let resumed: V2Events = json_ok(
        web.get(&format!(
            "/api/v2/events?epoch={}&after={}",
            start.cursor.epoch, start.cursor.sequence
        ))
        .await,
    );
    assert!(!legacy.gap && !resumed.gap);
    let [old] = legacy.events.as_slice() else {
        panic!("expected one v1 write event")
    };
    let [new] = resumed.events.as_slice() else {
        panic!("expected one v2 write event")
    };
    assert_eq!(old.workspace_id, id);
    assert_eq!(new.workspace_id, Some(id));
    assert_eq!(old.action, "workspace.create_manual");
    assert_eq!(new.action, old.action);
    assert_eq!(new.origin, ActionOrigin::HumanAuthenticated);
    assert_eq!(old.origin, ActionOrigin::DaemonRpc);
    assert_eq!(new.cursor, reply.cursor);
    assert_eq!(new.cursor.sequence, old.cursor);
    let resumed: V2Events = json_ok(
        web.get(&format!(
            "/api/v2/events?epoch={}&after={}",
            new.cursor.epoch, new.cursor.sequence
        ))
        .await,
    );
    assert!(resumed.events.is_empty());
    let stale_epoch: V2Events = json_ok(
        web.get(&format!("/api/v2/events?epoch={}&after=0", Uuid::new_v4()))
            .await,
    );
    assert!(stale_epoch.gap);
    assert_eq!(stale_epoch.cursor, reply.cursor);

    for (path, status, code) in [
        (
            "/api/v1/events?after=-1",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v1/events?cursor=0",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v2/events?after=0",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v2/events?epoch=bogus&after=0",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v2/events?epoch=00000000-0000-0000-0000-000000000000",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v2/events?after=0&after=1",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v2/events?after=bogus",
            StatusCode::BAD_REQUEST,
            "invalid_cursor",
        ),
        (
            "/api/v1/workspaces/invalid/state",
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            "/api/v2/workspaces/invalid/state",
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            "/api/v2/workspaces/00000000-0000-0000-0000-000000000000/state",
            StatusCode::NOT_FOUND,
            "workspace_not_found",
        ),
    ] {
        assert_http_error(web.get(path).await, status, code);
    }
    web.stop().await;
}

#[tokio::test]
async fn live_http_catalog_explains_workspace_pane_and_session_eligibility() {
    use daedalus_proto::PaneRole;

    let web = LiveWorkbench::start().await;
    let v1: Value = json_ok(web.get("/api/v1/actions").await);
    assert_eq!(v1, json!({"version": VERSION, "actions": catalog()}));
    let v2: Value = json_ok(web.get("/api/v2/actions").await);
    assert_eq!(v2["version"], daedalus_proto::actions_v2::VERSION);
    assert!(catalog_entry(&v2, "agent.join").get("available").is_none());

    let registry = &web.routes.registry;
    let first = registry
        .create_workspace(
            "First".into(),
            web.directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap();
    let second = registry
        .create_workspace(
            "Second".into(),
            web.directory.path().into(),
            Default::default(),
        )
        .await
        .unwrap();
    let pane = registry
        .spawn_pane(
            first.id,
            PaneRole::Runner,
            None,
            None,
            80,
            24,
            Default::default(),
        )
        .await
        .unwrap();
    let scoped: Value = json_ok(
        web.get(&format!("/api/v2/actions?pane_id={}", pane.id))
            .await,
    );
    assert_unavailable(&scoped, "settings.get", "Select an available workspace.");
    assert_unavailable(&scoped, "recovery.open", "Select an available workspace.");
    assert_unavailable(&scoped, "session.inspect", "Identify the UI session.");
    let dormant: Value = json_ok(
        web.get(&format!("/api/v2/actions?workspace_id={}", second.id))
            .await,
    );
    for id in ["recovery.list", "recovery.open", "recovery.discard"] {
        assert_eq!(catalog_entry(&dormant, id)["available"], true, "{id}");
    }
    let scoped: Value = json_ok(
        web.get(&format!(
            "/api/v2/actions?workspace_id={}&pane_id={}",
            second.id, pane.id
        ))
        .await,
    );
    assert_unavailable(
        &scoped,
        "terminal.input",
        "Select an available terminal in this workspace.",
    );
    assert_eq!(catalog_entry(&scoped, "settings.get")["available"], true);

    let scoped: Value = json_ok(
        web.get(&format!(
            "/api/v2/actions?workspace_id={}&pane_id={}&session_id={}",
            first.id,
            pane.id,
            Uuid::new_v4()
        ))
        .await,
    );
    for id in [
        "settings.get",
        "terminal.input",
        "session.inspect",
        "terminal.take_resize_ownership",
    ] {
        let action = catalog_entry(&scoped, id);
        assert_eq!(action["available"], true, "{id}");
        assert!(action["disabled_reason"].is_null());
    }
    assert_unavailable(
        &scoped,
        "agent.join",
        "Choose an Agent terminal to join the board.",
    );

    for query in [
        "workspace_id=invalid",
        "pane_id=invalid",
        "session_id=invalid",
        "filter=unknown",
        "pane_id=00000000-0000-0000-0000-000000000000&pane_id=00000000-0000-0000-0000-000000000000",
    ] {
        assert_http_error(
            web.get(&format!("/api/v2/actions?{query}")).await,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        );
    }
    let session_id = Some(Uuid::new_v4());
    let claim = ActionCall {
        session_id,
        request_id: Some(Uuid::new_v4()),
        request: V2Request::TakeResizeOwnership { pane_id: pane.id },
    };
    let reply: daedalus_proto::actions_v2::ActionReply =
        json_ok(web.call(&claim, &web.bearer).await);
    assert_eq!(
        reply.result,
        daedalus_proto::actions_v2::ActionValue::ResizeOwner { owner: session_id }
    );
    registry.close_pane(pane.id).await.unwrap();
    let scoped: Value = json_ok(
        web.get(&format!(
            "/api/v2/actions?workspace_id={}&pane_id={}",
            first.id, pane.id
        ))
        .await,
    );
    assert_unavailable(
        &scoped,
        "terminal.input",
        "Select an available terminal in this workspace.",
    );
    web.stop().await;
}

fn catalog_entry<'a>(catalog: &'a Value, id: &str) -> &'a Value {
    catalog["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap()
}

fn assert_unavailable(catalog: &Value, id: &str, reason: &str) {
    let entry = catalog_entry(catalog, id);
    assert_eq!(entry["available"], false);
    assert_eq!(entry["disabled_reason"], reason);
}

#[tokio::test]
async fn live_http_rejects_mismatched_and_oversized_action_bodies_before_mutating() {
    use daedalus_proto::actions_v2::{ActionReply, EventPage};

    let web = LiveWorkbench::start().await;
    let call = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: V2Request::CreateManualWorkspace {
            name: "One retry".into(),
            root_dir: web.directory.path().into(),
        },
    };
    let encoded = serde_json::to_string(&call).unwrap();
    let auth = [("Authorization", web.bearer.as_str())];
    let json_headers = [auth[0], ("Content-Type", "application/json")];
    let typed = "/api/v2/actions/workspace.create_manual";
    let legacy = "/api/v1/actions/workspace.state";
    let initial: EventPage = json_ok(web.get("/api/v2/events").await);
    assert_http_error(
        web.request("POST", typed, &auth, &encoded).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "invalid_content_type",
    );

    for (path, body, code) in [
        (typed, "{".to_owned(), "invalid_request"),
        (
            "/api/v2/actions/workspace.close",
            encoded,
            "invalid_request",
        ),
        (
            legacy,
            r#"{"action":"terminal.close","pane_id":"00000000-0000-0000-0000-000000000000"}"#
                .to_owned(),
            "invalid_request",
        ),
        (legacy, " ".repeat(MAX_V1_ACTION_BYTES + 1), "invalid_body"),
        (typed, " ".repeat(MAX_V2_ACTION_BYTES + 1), "invalid_body"),
    ] {
        assert_http_error(
            web.request("POST", path, &json_headers, &body).await,
            StatusCode::BAD_REQUEST,
            code,
        );
    }
    assert_http_error(
        web.request("DELETE", typed, &auth, "").await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    assert_http_error(
        web.get("/missing.js").await,
        StatusCode::NOT_FOUND,
        "not_found",
    );

    let permits = web.routes.actions.acquire_many(MAX_ACTIONS).await.unwrap();
    assert_http_error(
        web.call(&call, &web.bearer).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
    );
    let after: EventPage = json_ok(web.get("/api/v2/events").await);
    assert_eq!(after, initial);
    assert!(web.routes.registry.list_workspaces().await.is_empty());
    drop(permits);

    let committed: ActionReply = json_ok(web.call(&call, &web.bearer).await);
    let after: EventPage = json_ok(
        web.get(&format!(
            "/api/v2/events?epoch={}&after={}",
            initial.cursor.epoch, initial.cursor.sequence
        ))
        .await,
    );
    assert_eq!(after.events.len(), 1);
    assert_eq!(after.events[0].cursor, committed.cursor);
    assert_eq!(after.events[0].origin, ActionOrigin::Http);
    assert_eq!(web.routes.registry.list_workspaces().await.len(), 1);

    let workspace_id = after.events[0].workspace_id.unwrap();
    let missing_executable = web.directory.path().join("nonexistent-workbench-program");
    let failing_launch = ActionCall {
        request_id: Some(Uuid::new_v4()),
        session_id: None,
        request: V2Request::SpawnPane {
            workspace_id,
            role: daedalus_proto::PaneRole::Runner,
            command: Some(vec![missing_executable.to_str().unwrap().into()]),
            shell: None,
            cols: 80,
            rows: 24,
            env: Default::default(),
        },
    };
    let failure = web.call(&failing_launch, &web.bearer).await;
    assert!(!failure.body().contains("nonexistent-workbench-program"));
    assert_http_error(failure, StatusCode::INTERNAL_SERVER_ERROR, "spawn_failed");
    let state = web
        .routes
        .registry
        .workspace_state(workspace_id)
        .await
        .unwrap();
    assert!(state.panes.is_empty());
    assert_eq!(web.routes.registry.action_cursor().await, committed.cursor);
    web.stop().await;
}

#[tokio::test]
async fn client_local_http_registration_receipts_and_journal_are_isolated() {
    use daedalus_proto::actions_v2::client_local::{
        ClientCommand, ClientReply, ClientType, Completion, Output, Receipt, Status,
    };
    use daedalus_proto::actions_v2::{ActionReply, ActionValue, EventPage};
    let web = LiveWorkbench::start().await;
    let origin = web.routes.origin.as_str();
    let post = |route, bearer, body: String| {
        let web = &web;
        async move {
            web.request(
                "POST",
                route,
                &[
                    ("Authorization", bearer),
                    ("Origin", origin),
                    ("Content-Type", "application/json"),
                ],
                &body,
            )
            .await
        }
    };
    let register = "/api/v2/client/register";
    let command = "/api/v2/client/command";
    let session = Uuid::new_v4();
    let registration = json!({"session_id": session, "clipboard": true});
    assert_eq!(
        post(register, "Bearer automation-key", registration.to_string())
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        web.request(
            "POST",
            register,
            &[
                ("Authorization", &web.bearer),
                ("Content-Type", "application/json")
            ],
            &registration.to_string()
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    let tab: Value = json_ok(post(register, &web.bearer, registration.to_string()).await);
    assert_eq!(tab["poll_viewer"], true);
    let second_session = Uuid::new_v4();
    let second_tab: Value = json_ok(
        post(
            register,
            &web.bearer,
            json!({"session_id": second_session, "clipboard": true}).to_string(),
        )
        .await,
    );
    let listing = ActionCall {
        session_id: None,
        request_id: None,
        request: V2Request::ListClientSessions {},
    };
    let ActionReply {
        result: ActionValue::ClientSessions(sessions),
        ..
    } = json_ok(web.call(&listing, "Bearer automation-key").await)
    else {
        panic!("client session list")
    };
    let mut expected_sessions = [session, second_session];
    expected_sessions.sort_unstable();
    assert_eq!(sessions.len(), expected_sessions.len());
    for (entry, expected) in sessions.iter().zip(expected_sessions) {
        assert_eq!(entry.session_id, expected);
        assert_eq!(entry.client_type, ClientType::Browser);
        assert!(
            entry
                .capabilities
                .iter()
                .any(|id| id == "clipboard.write_text")
        );
    }
    let owner = format!("Bearer {}", tab["credential"].as_str().unwrap());
    let wrong_owner = format!("Bearer {}", second_tab["credential"].as_str().unwrap());
    let initial: EventPage = json_ok(web.get("/api/v2/events").await);
    let call = ActionCall {
        session_id: Some(session),
        request_id: Some(Uuid::new_v4()),
        request: V2Request::ClipboardWriteText {
            text: "disposable private text".into(),
        },
    };
    let ActionReply {
        result: ActionValue::ClientReceipt(receipt),
        ..
    } = json_ok(web.call(&call, "Bearer automation-key").await)
    else {
        panic!("receipt")
    };
    assert_eq!(
        web.call(&call, &web.bearer).await.status(),
        StatusCode::BAD_REQUEST
    );
    let status = |receipt| ActionCall {
        session_id: None,
        request_id: None,
        request: V2Request::ClientRequestStatus { receipt },
    };
    assert_eq!(
        web.call(&status(Receipt(Uuid::new_v4())), &web.bearer)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let poll = serde_json::to_string(&ClientCommand::Poll).unwrap();
    assert_eq!(
        post(command, &web.bearer, poll.clone()).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        json_ok::<ClientReply>(post(command, &wrong_owner, poll.clone()).await),
        ClientReply::Prompt(None)
    );
    let ClientReply::Prompt(Some(prompt)) = json_ok(post(command, &owner, poll).await) else {
        panic!("prompt")
    };
    let approval_id = prompt.approval_id;
    let begin = serde_json::to_string(&ClientCommand::Begin { approval_id }).unwrap();
    assert_eq!(
        post(command, &wrong_owner, begin.clone()).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        json_ok::<ClientReply>(post(command, &owner, begin).await),
        ClientReply::Ok
    );
    let finish = serde_json::to_string(&ClientCommand::Finish {
        approval_id,
        outcome: Completion::Completed(Output::Done),
    })
    .unwrap();
    assert_eq!(
        json_ok::<ClientReply>(post(command, &owner, finish.clone()).await),
        ClientReply::Ok
    );
    assert_eq!(
        post(command, &owner, finish).await.status(),
        StatusCode::BAD_REQUEST
    );

    let result: ActionReply = json_ok(web.call(&status(receipt.clone()), &web.bearer).await);
    assert_eq!(
        result.result,
        ActionValue::ClientStatus(Status::Completed(Output::Done))
    );
    let browser_catalog: Value = json_ok(
        web.get(&format!("/api/v2/actions?session_id={session}"))
            .await,
    );
    assert_unavailable(
        &browser_catalog,
        "app.open_editor",
        "The selected client does not support this operation.",
    );
    let editor_file = web.directory.path().join("file.toml");
    std::fs::write(&editor_file, "version = 1\n").unwrap();
    let rejected_editor = ActionCall {
        request_id: Some(Uuid::new_v4()),
        request: V2Request::OpenEditor {
            path: editor_file,
            line: Some(1),
            column: None,
        },
        ..call
    };
    assert_http_error(
        web.call(&rejected_editor, &web.bearer).await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    let response = web
        .get(&format!(
            "/api/v2/events?epoch={}&after={}",
            initial.cursor.epoch, initial.cursor.sequence
        ))
        .await;
    assert!(!response.body().contains("disposable private text"));
    assert!(!response.body().contains(&receipt.0.to_string()));
    assert!(!response.body().contains(&approval_id.to_string()));
    let page: EventPage = json_ok(response);
    assert_eq!(page.events.len(), 1);
    assert_eq!(page.events[0].action, "clipboard.write_text");
    assert_eq!(page.events[0].origin, ActionOrigin::AutomationAuthenticated);
    assert_eq!(page.events[0].workspace_id, None);
    web.stop().await;
}

/// Reads `const name = { key: "label", ... };` from an embedded browser module.
fn browser_label_table(module: &str, name: &str) -> std::collections::BTreeMap<String, String> {
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find(&format!("const {name} = {{")).unwrap();
    let body = &source[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
    body.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (key, label) = entry.split_once(':').unwrap();
            let unquote = |text: &str| text.trim().trim_matches('"').to_owned();
            (unquote(key), unquote(label))
        })
        .collect()
}

/// Reads `const name = ["a", "b"];` from an embedded browser module.
fn browser_string_list(module: &str, name: &str) -> Vec<String> {
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find(&format!("const {name} = [")).unwrap();
    let body = &source[start..];
    let body = &body[body.find('[').unwrap()..=body.find("];").unwrap()];
    serde_json::from_str(body).unwrap()
}

/// Reads `const name = new Map([["key", "label"], ...]);` from an embedded browser module, in order.
fn browser_map_entries(module: &str, name: &str) -> Vec<(String, String)> {
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find(&format!("const {name} = new Map(")).unwrap();
    let body = &source[start..];
    let body = &body[body.find('(').unwrap() + 1..body.find(");").unwrap()];
    serde_json::from_str(body).unwrap()
}

/// Reads `const name = new Map([["key", "label"], ...]);` from an embedded browser module.
fn browser_map_table(module: &str, name: &str) -> std::collections::BTreeMap<String, String> {
    browser_map_entries(module, name).into_iter().collect()
}

#[test]
fn browser_runner_tables_match_the_runner_presets() {
    use daedalus_proto::RunnerPreset;
    let cargo = [RunnerPreset::CargoTest, RunnerPreset::CargoCheck];
    fn table(
        value: impl Fn(RunnerPreset) -> Option<&'static str>,
    ) -> std::collections::BTreeMap<String, String> {
        RunnerPreset::ALL
            .into_iter()
            .filter_map(|preset| Some((preset.id().to_owned(), value(preset)?.to_owned())))
            .collect()
    }
    assert_eq!(
        browser_map_table("/workbench-ui.js", "terminalRunnerLabels"),
        table(|preset| cargo.contains(&preset).then_some(preset.label()))
    );
    assert_eq!(
        browser_map_table("/workbench-pane-footer.js", "runnerWidgetNames"),
        table(RunnerPreset::default_widget_name)
    );
}

/// The Settings pane-widget preset choices per role: `paneWidgetPresets` in
/// workbench-settings-pane-widgets.js spreads `terminalRunnerLabels` from workbench-ui.js, so the spread is expanded from that Map in its order.
#[test]
fn browser_pane_widget_presets_match_the_runner_presets() {
    use daedalus_proto::{PaneRole, RunnerPreset};
    let (_, bytes) = super::assets::find("/workbench-settings-pane-widgets.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find("const paneWidgetPresets = {").unwrap();
    let body = &source[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
    let runner_labels = serde_json::to_string(&browser_map_entries(
        "/workbench-ui.js",
        "terminalRunnerLabels",
    ))
    .unwrap();
    let spread = &runner_labels[1..runner_labels.len() - 1];
    let browser: std::collections::BTreeMap<String, Vec<(String, String)>> = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (role, list) = line.split_once(':').unwrap();
            let list = list
                .trim()
                .trim_end_matches(',')
                .replace("...terminalRunnerLabels", spread);
            (role.to_owned(), serde_json::from_str(&list).unwrap())
        })
        .collect();
    // The browser lists the preset named after the role first, then the rest in `RunnerPreset::ALL` order.
    let presets = |role: PaneRole, own: Option<RunnerPreset>| {
        own.into_iter()
            .chain(
                RunnerPreset::ALL
                    .into_iter()
                    .filter(|preset| preset.allowed_for(role) && Some(*preset) != own),
            )
            .map(|preset| (preset.id().to_owned(), preset.label().to_owned()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        browser,
        std::collections::BTreeMap::from([
            ("runner".to_owned(), presets(PaneRole::Runner, None)),
            (
                "service".to_owned(),
                presets(PaneRole::Service, Some(RunnerPreset::Service))
            ),
        ])
    );
}

#[test]
fn browser_agent_tables_match_the_default_agent_list() {
    use daedalus_proto::actions::DefaultAgent;
    let names = |agents: &[DefaultAgent]| -> std::collections::BTreeMap<String, String> {
        agents
            .iter()
            .map(|agent| (agent.id().to_owned(), agent.display_name().to_owned()))
            .collect()
    };
    let launchable: Vec<_> = DefaultAgent::ALL
        .into_iter()
        .filter(|agent| *agent != DefaultAgent::Shell)
        .collect();
    assert_eq!(
        browser_label_table("/workbench.js", "terminalAgentNames"),
        names(&launchable)
    );
    assert_eq!(
        browser_label_table("/workbench-settings-launch.js", "executablePresetNames"),
        names(&DefaultAgent::PROGRAMS)
    );
    let (_, bytes) = super::assets::find("/workbench-pane-form.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let table = source
        .split_once("const agentPrograms = ")
        .unwrap()
        .1
        .split_once(';')
        .unwrap()
        .0;
    let programs: serde_json::Value = serde_json::from_str(table).unwrap();
    let expected = std::iter::once(DefaultAgent::Shell)
        .chain(DefaultAgent::PROGRAMS)
        .map(|agent| serde_json::json!([agent.id(), agent.icon(), agent.aliases(), agent.argv()]))
        .collect::<Vec<_>>();
    assert_eq!(programs, serde_json::Value::Array(expected));
}

#[test]
fn browser_action_and_origin_labels_match_the_desktop() {
    use daedalus_proto::actions::ACTION_LABELS;
    let module = "/workbench-diagnostics-report.js";

    let rust_actions: std::collections::BTreeMap<String, String> = ACTION_LABELS
        .iter()
        .map(|(id, label)| ((*id).to_owned(), (*label).to_owned()))
        .collect();
    assert_eq!(
        rust_actions.len(),
        ACTION_LABELS.len(),
        "duplicate action id"
    );
    assert_eq!(browser_label_table(module, "actionLabels"), rust_actions);

    // The match fails to compile when a variant is added without a label row here.
    let every_origin = |origin: ActionOrigin| match origin {
        ActionOrigin::DaemonRpc
        | ActionOrigin::DesktopDeclared
        | ActionOrigin::CliDeclared
        | ActionOrigin::Http
        | ActionOrigin::HumanAuthenticated
        | ActionOrigin::AutomationAuthenticated
        | ActionOrigin::DaemonBackground
        | ActionOrigin::LocalHook => origin,
    };
    let rust_origins: std::collections::BTreeMap<String, String> = [
        ActionOrigin::DaemonRpc,
        ActionOrigin::DesktopDeclared,
        ActionOrigin::CliDeclared,
        ActionOrigin::Http,
        ActionOrigin::HumanAuthenticated,
        ActionOrigin::AutomationAuthenticated,
        ActionOrigin::DaemonBackground,
        ActionOrigin::LocalHook,
    ]
    .map(every_origin)
    .into_iter()
    .map(|origin| {
        let key = serde_json::to_value(origin).unwrap();
        (key.as_str().unwrap().to_owned(), origin.label().to_owned())
    })
    .collect();
    assert_eq!(browser_label_table(module, "originLabels"), rust_origins);
}

/// Keys a label table by each variant's serde name, as the browser tables are keyed.
fn serde_label_table<T: serde::Serialize + Copy>(
    variants: &[T],
    label: impl Fn(T) -> &'static str,
) -> std::collections::BTreeMap<String, String> {
    variants
        .iter()
        .map(|variant| {
            let key = serde_json::to_value(variant).unwrap();
            (key.as_str().unwrap().to_owned(), label(*variant).to_owned())
        })
        .collect()
}

#[test]
fn browser_plan_status_labels_match_the_desktop() {
    use daedalus_proto::agent_plan::{PlanStatus, TaskStatus};
    let module = "/workbench-agent-plans.js";

    // The matches fail to compile when a variant is added without a row here.
    let every_plan = |status: PlanStatus| match status {
        PlanStatus::WaitingForPlan
        | PlanStatus::AwaitingApproval
        | PlanStatus::Running
        | PlanStatus::Completed
        | PlanStatus::Cancelled => status,
    };
    let plans = [
        PlanStatus::WaitingForPlan,
        PlanStatus::AwaitingApproval,
        PlanStatus::Running,
        PlanStatus::Completed,
        PlanStatus::Cancelled,
    ]
    .map(every_plan);
    assert_eq!(
        browser_label_table(module, "planStatus"),
        serde_label_table(&plans, PlanStatus::label)
    );

    let every_task = |status: TaskStatus| match status {
        TaskStatus::WaitingOnPrerequisites
        | TaskStatus::WaitingForAssignee
        | TaskStatus::WaitingForWriter
        | TaskStatus::Ready
        | TaskStatus::Running
        | TaskStatus::Blocked
        | TaskStatus::Interrupted
        | TaskStatus::Done
        | TaskStatus::Cancelled => status,
    };
    let tasks = [
        TaskStatus::WaitingOnPrerequisites,
        TaskStatus::WaitingForAssignee,
        TaskStatus::WaitingForWriter,
        TaskStatus::Ready,
        TaskStatus::Running,
        TaskStatus::Blocked,
        TaskStatus::Interrupted,
        TaskStatus::Done,
        TaskStatus::Cancelled,
    ]
    .map(every_task);
    assert_eq!(
        browser_label_table(module, "planTaskStatus"),
        serde_label_table(&tasks, TaskStatus::label)
    );
}

#[test]
fn browser_known_reads_match_the_non_mutating_catalog() {
    use daedalus_proto::actions_v2::{ActionKind, action_ids};
    let (_, bytes) = super::assets::find("/workbench-transport.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find("const knownReads = new Set([").unwrap();
    let body = &source[start..];
    let body = &body[body.find('[').unwrap() + 1..body.find("]);").unwrap()];
    let browser: Vec<&str> = body
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.trim_matches('"'))
        .collect();
    let unique: std::collections::BTreeSet<&str> = browser.iter().copied().collect();
    assert_eq!(unique.len(), browser.len(), "duplicate id in knownReads");

    let reads: std::collections::BTreeSet<&str> = action_ids()
        .iter()
        .copied()
        .filter(|id| !ActionKind::from_id(id).unwrap().mutates())
        .collect();
    assert_eq!(unique, reads);
}

#[test]
fn browser_role_tables_match_the_pane_roles() {
    use daedalus_proto::PaneRole;
    assert_eq!(
        browser_label_table("/workbench.js", "roleLabels"),
        serde_label_table(&PaneRole::ALL, PaneRole::label)
    );
    assert_eq!(
        browser_string_list("/workbench-split-layout.js", "splitRoles"),
        PaneRole::ALL
            .map(|role| serde_json::to_value(role)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned())
            .to_vec()
    );
    assert_eq!(
        browser_label_table("/workbench-setup.js", "reviewLabels"),
        serde_label_table(&PaneRole::ALL, PaneRole::setup_label)
    );
}

#[test]
fn browser_process_labels_match_the_pane_status_labels() {
    use daedalus_proto::PaneStatus;
    // The match fails to compile when a variant is added without a row here.
    let every_status = |status: PaneStatus| match status {
        PaneStatus::Starting | PaneStatus::Idle | PaneStatus::Busy | PaneStatus::Exited { .. } => {
            status
        }
    };
    let rust: std::collections::BTreeMap<String, String> = [
        PaneStatus::Starting,
        PaneStatus::Idle,
        PaneStatus::Busy,
        PaneStatus::Exited { code: None },
    ]
    .map(every_status)
    .into_iter()
    .filter_map(|status| {
        let label = status.process_label()?;
        let key = serde_json::to_value(status).unwrap();
        Some((key.as_str().unwrap().to_owned(), label.to_owned()))
    })
    .collect();
    assert_eq!(
        browser_label_table("/workbench-terminal-tabs.js", "terminalProcessDescriptions"),
        rust
    );
}

#[test]
fn browser_status_level_tables_match_the_status_levels() {
    use daedalus_proto::StatusLevel;
    assert_eq!(
        browser_label_table(
            "/workbench-workspace-rail-model.js",
            "workspaceStatusLevels"
        ),
        serde_label_table(&StatusLevel::ALL, StatusLevel::label)
    );
    assert_eq!(
        browser_label_table("/workbench-widget-cards.js", "widgetLevels"),
        serde_label_table(&StatusLevel::ALL, StatusLevel::severity_label)
    );
}

/// Reads `const name = { key: ["a", "b"], ... };` from an embedded browser module.
fn browser_array_table(
    module: &str,
    name: &str,
) -> std::collections::BTreeMap<String, Vec<String>> {
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let start = source.find(&format!("const {name} = {{")).unwrap();
    let body = &source[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
    body.split(']')
        .map(|entry| entry.trim().trim_start_matches(',').trim())
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (key, values) = entry.split_once(':').unwrap();
            let values = serde_json::from_str(&format!("{}]", values.trim())).unwrap();
            (key.trim().trim_matches('"').to_owned(), values)
        })
        .collect()
}

#[test]
fn browser_agent_status_tables_match_the_agent_states() {
    use daedalus_proto::{AgentState, PaneStatus};
    // The match fails to compile when a state is added without updating `ALL`.
    let every_state = |state: AgentState| match state {
        AgentState::Idle
        | AgentState::Thinking
        | AgentState::WaitingForApproval
        | AgentState::Error => state,
    };
    assert_eq!(AgentState::ALL.map(every_state), AgentState::ALL);

    let first = |table: std::collections::BTreeMap<String, Vec<String>>, column: usize| {
        table
            .into_iter()
            .map(|(key, values)| (key, values[column].clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let header = browser_array_table("/workbench-split-layout.js", "agentHeaderStates");
    let mut labels = serde_label_table(&AgentState::ALL, AgentState::header_label);
    let mut descriptions = serde_label_table(&AgentState::ALL, AgentState::header_description);
    let mut rail = serde_label_table(&AgentState::ALL, AgentState::rail_label);
    // Idle and error have the same presentation for inferred and reported states.
    use daedalus_proto::ProgramState;
    for (state, label, description) in [
        (ProgramState::Blocked, "Blocked", "Agent blocked"),
        (ProgramState::Working, "Working", "Agent working"),
        (ProgramState::Done, "Done", "Agent done"),
    ] {
        let key = serde_json::to_value(state).unwrap();
        let key = key.as_str().unwrap();
        labels.insert(key.into(), label.into());
        descriptions.insert(key.into(), description.into());
        rail.insert(key.into(), label.into());
    }
    assert_eq!(first(header.clone(), 0), labels);
    assert_eq!(first(header, 1), descriptions);

    // The rail table also holds the process words shown when an Agent reports no state.
    for status in [PaneStatus::Starting, PaneStatus::Busy, PaneStatus::Idle] {
        let key = serde_json::to_value(status).unwrap();
        let key = key.as_str().unwrap().to_owned();
        let label = status.process_label().unwrap().to_owned();
        // `idle` is both an Agent state and a process status; both read "Idle".
        assert!(rail.get(&key).is_none_or(|existing| *existing == label));
        rail.insert(key, label);
    }
    assert_eq!(
        first(
            browser_array_table("/workbench-workspace-rail-model.js", "workspaceAgentLabels"),
            0
        ),
        rail
    );
}

/// Fills a `workbench-journal.js` activity template the way `activityText` does.
fn browser_activity_text(
    templates: &std::collections::BTreeMap<String, String>,
    agent_labels: &std::collections::BTreeMap<String, String>,
    kind: &daedalus_proto::ActivityKind,
) -> String {
    use daedalus_proto::{ActivityKind, PaneRole, StatusLevel};
    let value = serde_json::to_value(kind).unwrap();
    let (tag, data) = match &value {
        Value::String(tag) => (tag.clone(), Value::Null),
        Value::Object(map) => {
            let (tag, data) = map.iter().next().unwrap();
            (tag.clone(), data.clone())
        }
        other => panic!("unexpected activity shape {other}"),
    };
    if let ActivityKind::Agent { .. } = kind {
        return agent_labels[data["state"].as_str().unwrap()].clone();
    }
    let key = match kind {
        ActivityKind::Exit {
            exit_code: None, ..
        } => "ExitWithoutCode".to_owned(),
        _ => tag,
    };
    let mut text = templates[&key].clone();
    while let Some(start) = text.find('{') {
        let end = start + text[start..].find('}').unwrap();
        let field = &text[start + 1..end];
        let filled = match field {
            "role" => serde_json::from_value::<PaneRole>(data["role"].clone())
                .unwrap()
                .label()
                .to_owned(),
            "row" => (data["abs_row"].as_u64().unwrap() + 1).to_string(),
            "level" => StatusLevel::from_id(data["level"].as_str().unwrap())
                .unwrap()
                .label()
                .to_owned(),
            field => data[field].to_string(),
        };
        text.replace_range(start..=end, &filled);
    }
    text
}

#[test]
fn browser_activity_text_matches_the_desktop() {
    use daedalus_proto::{ActivityKind, AgentState, PaneId, PaneRole, StatusLevel};
    let module = "/workbench-journal.js";
    let agent_labels = browser_label_table(module, "agentActivityLabels");
    assert_eq!(
        agent_labels,
        serde_label_table(&AgentState::ALL, AgentState::activity_label)
    );
    let journal = browser_map_table(module, "journalActivityText");
    let mut recap = journal.clone();
    recap.extend(browser_map_table(module, "recapActivityText"));

    let pane_id = PaneId::new();
    let mut kinds = vec![
        ActivityKind::AgentOutput {
            pane_id,
            abs_row: 12,
            pane_seq: 3,
            history_generation: 1,
        },
        ActivityKind::Ports { bound: 3 },
        ActivityKind::Containers {
            total: 4,
            unhealthy: 1,
        },
        ActivityKind::Git,
        ActivityKind::ExternalCleared,
    ];
    kinds.extend(AgentState::ALL.map(|state| ActivityKind::Agent { pane_id, state }));
    kinds.extend(StatusLevel::ALL.map(|level| ActivityKind::External { level }));
    for role in PaneRole::ALL {
        kinds.push(ActivityKind::Command {
            pane_id,
            role,
            exit_code: 2,
        });
        kinds.push(ActivityKind::Exit {
            pane_id,
            role,
            exit_code: Some(1),
        });
        kinds.push(ActivityKind::Exit {
            pane_id,
            role,
            exit_code: None,
        });
    }
    // The match fails to compile when a kind is added without a sample above.
    for kind in &kinds {
        match kind {
            ActivityKind::AgentOutput { .. }
            | ActivityKind::Agent { .. }
            | ActivityKind::Command { .. }
            | ActivityKind::Exit { .. }
            | ActivityKind::Ports { .. }
            | ActivityKind::Containers { .. }
            | ActivityKind::Git
            | ActivityKind::External { .. }
            | ActivityKind::ExternalCleared => {}
        }
    }

    for kind in &kinds {
        assert_eq!(
            browser_activity_text(&journal, &agent_labels, kind),
            kind.journal_text(),
            "journal text for {kind:?}"
        );
        assert_eq!(
            browser_activity_text(&recap, &agent_labels, kind),
            kind.to_string(),
            "recap text for {kind:?}"
        );
    }
}

#[test]
fn browser_approval_policy_labels_match_the_approval_modes() {
    use daedalus_proto::agent_bus::ApprovalMode;
    // The match fails to compile when a mode is added without updating `ALL`.
    let every_mode = |mode: ApprovalMode| match mode {
        ApprovalMode::RequireApproval | ApprovalMode::AutoStart => mode,
    };
    assert_eq!(ApprovalMode::ALL.map(every_mode), ApprovalMode::ALL);

    let module = "/workbench-agent-model.js";
    assert_eq!(
        browser_label_table(module, "policyLabels"),
        serde_label_table(&ApprovalMode::ALL, ApprovalMode::label)
    );
    assert_eq!(
        browser_label_table(module, "submitLabels"),
        serde_label_table(&ApprovalMode::ALL, ApprovalMode::submit_label)
    );

    // The policy buttons in the header's policy popover: `data-board-policy="id">Label</button>`.
    let (_, bytes) = super::assets::find("/").unwrap();
    let html = std::str::from_utf8(bytes).unwrap();
    let marker = "data-board-policy=\"";
    let buttons = html
        .match_indices(marker)
        .map(|(at, _)| {
            let rest = &html[at + marker.len()..];
            let (id, rest) = rest.split_once('"').unwrap();
            let text = &rest[rest.find('>').unwrap() + 1..rest.find("</button>").unwrap()];
            (id.to_owned(), text.to_owned())
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        buttons,
        serde_label_table(&ApprovalMode::ALL, ApprovalMode::label)
    );
}

/// Evaluates one `describeAgentEvent` return expression, `piece + piece + ...`, against an event.
fn browser_event_text(
    expression: &str,
    event: &Value,
    functions: &std::collections::BTreeMap<&str, std::collections::BTreeMap<String, String>>,
    result_label: &str,
) -> String {
    let field = |path: &str| {
        path.split('.')
            .fold(event, |value, key| &value[key])
            .as_str()
            .unwrap_or_else(|| panic!("event field {path} in {event}"))
            .to_owned()
    };
    expression
        .split(" + ")
        .map(|piece| {
            if piece.starts_with('"') {
                serde_json::from_str::<String>(piece).unwrap()
            } else if piece == "resultLabel(event)" {
                browser_event_text(result_label, event, functions, result_label)
            } else if let Some(path) = piece.strip_prefix("event.") {
                match path.strip_suffix(".slice(0, 8)") {
                    Some(path) => field(path)[..8].to_owned(),
                    None => field(path),
                }
            } else {
                let (function, argument) =
                    piece.strip_suffix(')').unwrap().split_once("(").unwrap();
                let key = field(argument.strip_prefix("event.").unwrap());
                functions[function][&key].clone()
            }
        })
        .collect()
}

#[test]
fn browser_agent_event_text_matches_the_desktop() {
    use daedalus_proto::PaneId;
    use daedalus_proto::agent_bus::{ApprovalMode, EventKind, Outcome, Task};
    use daedalus_proto::agent_team::{AgentClient, AgentRequest};

    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "worker".into(),
        goal: "Ship it".into(),
        done_when: "Tests pass".into(),
        artifacts: Vec::new(),
        claimed: false,
        created_at_ms: 0,
        claimed_at_ms: None,
    };
    let mut events = vec![
        EventKind::Joined {
            name: "worker".into(),
            pane: PaneId::new(),
        },
        EventKind::ParticipantLeft {
            name: "worker".into(),
        },
        EventKind::OrchestratorSelected {
            name: "lead".into(),
        },
        EventKind::TaskProposed { task: task.clone() },
        EventKind::TaskRejected {
            task: task.id,
            to: "worker".into(),
        },
        EventKind::TaskDispatched { task: task.clone() },
        EventKind::TaskClaimed {
            name: "worker".into(),
            task: task.id,
        },
        EventKind::TaskCancelled {
            by: "lead".into(),
            task: task.id,
            to: "worker".into(),
        },
        EventKind::Message {
            from: "lead".into(),
            to: "worker".into(),
            text: "Hello".into(),
        },
        EventKind::AgentRequested {
            request: AgentRequest {
                id: uuid::Uuid::new_v4(),
                from: "lead".into(),
                role: "docs".into(),
                client: AgentClient::Codex,
                model: None,
                reason: "Needs docs".into(),
                requested_at_ms: 1,
            },
        },
        EventKind::AgentRequestStarted {
            request: uuid::Uuid::new_v4(),
            name: "docs".into(),
        },
        EventKind::AgentRequestDeclined {
            request: uuid::Uuid::new_v4(),
            role: "docs".into(),
        },
        EventKind::BriefUndelivered {
            name: "worker".into(),
            brief: "Run: dae next".into(),
        },
        EventKind::PlanTaskReady {
            plan: uuid::Uuid::new_v4(),
            task_id: "drag-anchor".into(),
            assignee: "worker".into(),
        },
        EventKind::PlanSentBack {
            plan: uuid::Uuid::new_v4(),
            lead: "lead".into(),
        },
    ];
    events.extend(ApprovalMode::ALL.map(|mode| EventKind::ApprovalModeChanged { mode }));
    events.extend(Outcome::ALL.map(|outcome| EventKind::PlanTaskReported {
        plan: uuid::Uuid::new_v4(),
        task_id: "drag-anchor".into(),
        assignee: "worker".into(),
        lead: "lead".into(),
        outcome,
    }));
    events.extend(Outcome::ALL.map(|outcome| EventKind::TaskFinished {
        name: "worker".into(),
        task: task.id,
        outcome,
        result: "Done".into(),
    }));
    // The matches fail to compile when a kind or outcome is added without a sample above.
    let every_outcome = |outcome: Outcome| match outcome {
        Outcome::Completed | Outcome::Blocked => outcome,
    };
    assert_eq!(Outcome::ALL.map(every_outcome), Outcome::ALL);
    for event in &events {
        match event {
            EventKind::Joined { .. }
            | EventKind::ParticipantLeft { .. }
            | EventKind::OrchestratorSelected { .. }
            | EventKind::ApprovalModeChanged { .. }
            | EventKind::TaskProposed { .. }
            | EventKind::TaskRejected { .. }
            | EventKind::TaskDispatched { .. }
            | EventKind::TaskClaimed { .. }
            | EventKind::TaskFinished { .. }
            | EventKind::TaskCancelled { .. }
            | EventKind::Message { .. }
            | EventKind::PlanTaskReady { .. }
            | EventKind::PlanSentBack { .. }
            | EventKind::PlanTaskReported { .. }
            | EventKind::BriefUndelivered { .. }
            | EventKind::AgentRequested { .. }
            | EventKind::AgentRequestStarted { .. }
            | EventKind::AgentRequestDeclined { .. }
            | EventKind::Unknown => {}
        }
    }

    let module = "/workbench-agent-conversation.js";
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let body = &source[source.find("function describeAgentEvent(event) {").unwrap()..];
    let body = &body[..body.find("default:").unwrap()];
    let cases = body
        .lines()
        .filter_map(|line| line.trim().strip_prefix("case \""))
        .map(|line| {
            let (tag, rest) = line.split_once("\": return ").unwrap();
            (tag.to_owned(), rest.strip_suffix(';').unwrap().to_owned())
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let result = &source[source.find("function resultLabel(event) {").unwrap()..];
    let result = result[..result.find('}').unwrap()]
        .split_once("return ")
        .unwrap()
        .1
        .trim()
        .strip_suffix(';')
        .unwrap();
    let functions = std::collections::BTreeMap::from([
        (
            "policyLabel",
            browser_label_table("/workbench-agent-model.js", "policyLabels"),
        ),
        (
            "outcomeLabel",
            browser_label_table("/workbench-agent-board-copy.js", "outcomeLabels"),
        ),
        (
            "agentClientLabel",
            browser_label_table("/workbench-agent-board-copy.js", "clientLabels"),
        ),
    ]);
    assert_eq!(
        functions["outcomeLabel"],
        serde_label_table(&Outcome::ALL, Outcome::label)
    );

    let tags = events
        .iter()
        .map(|event| {
            serde_json::to_value(event).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        cases
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        tags
    );
    for event in &events {
        let value = serde_json::to_value(event).unwrap();
        let tag = value["kind"].as_str().unwrap();
        assert_eq!(
            browser_event_text(&cases[tag], &value, &functions, result),
            event.describe(),
            "event text for {tag}"
        );
    }
}

#[test]
fn browser_persistence_descriptions_match_the_persistence_health() {
    use daedalus_proto::PersistenceHealth;
    // The match fails to compile when a variant is added without updating `ALL`.
    let every_health = |health: PersistenceHealth| match health {
        PersistenceHealth::Durable
        | PersistenceHealth::TemporarySnapshotRejected
        | PersistenceHealth::NotConfigured => health,
    };
    assert_eq!(
        PersistenceHealth::ALL.map(every_health),
        PersistenceHealth::ALL
    );

    let module = "/workbench-diagnostics-report.js";
    assert_eq!(
        browser_label_table(module, "persistenceDescriptions"),
        serde_label_table(&PersistenceHealth::ALL, PersistenceHealth::description)
    );
    let (_, bytes) = super::assets::find(module).unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    assert!(
        source.contains(&format!(": \"{}\"", PersistenceHealth::UNAVAILABLE)),
        "browser fallback text"
    );

    // `observePersistence` warns for `if (health === "A" ...)` and clears for the
    // `else if (health === undefined || health === "B" ...)` branch.
    let (_, bytes) = super::assets::find("/workbench-workspace-tools.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let names = |line: &str| {
        line.split("health === \"")
            .skip(1)
            .map(|rest| rest.split_once('"').unwrap().0.to_owned())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let line = |prefix: &str| {
        source
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with(prefix))
            .unwrap()
    };
    let serde_names = |warns: bool| {
        PersistenceHealth::ALL
            .into_iter()
            .filter(|health| health.warning().is_some() == warns)
            .map(|health| {
                serde_json::to_value(health)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(names(line("if (health === ")), serde_names(true));
    assert_eq!(
        names(line("} else if (health === undefined")),
        serde_names(false)
    );
}

/// Splits a JavaScript expression at `separator` outside string literals and brackets.
fn split_browser_expression(text: &str, separator: char) -> Vec<&str> {
    let (mut pieces, mut start, mut depth, mut quoted, mut escaped) = (vec![], 0, 0, false, false);
    for (at, character) in text.char_indices() {
        if quoted {
            match character {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
            continue;
        }
        match character {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ if character == separator && depth == 0 => {
                pieces.push(text[start..at].trim());
                start = at + character.len_utf8();
            }
            _ => {}
        }
    }
    pieces.push(text[start..].trim());
    pieces.retain(|piece| !piece.is_empty());
    pieces
}

/// The local-action approval dialog in `workbench-client-local.js` words each prompt the way
/// `client_local::Prompt` does on the desktop.
#[test]
fn browser_local_action_prompt_matches_the_desktop() {
    use daedalus_proto::actions_v2::client_local::{DocumentKind, Prompt};
    use daedalus_proto::actions_v2::{ActionKind, action_ids};
    let (_, bytes) = super::assets::find("/workbench-client-local.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let statement = |prefix: &str| {
        let start = source.find(prefix).unwrap_or_else(|| panic!("{prefix}")) + prefix.len();
        let rest = &source[start..];
        rest[..rest.find(';').unwrap()].trim()
    };
    let literal = |text: &str| serde_json::from_str::<String>(text.trim()).unwrap();

    // `const kind = request.kind === "a" ? "A" : "B";`
    let (document, labels) = statement("const kind = request.kind === ")
        .split_once(" ? ")
        .unwrap();
    let (when_document, otherwise) = labels.split_once(" : ").unwrap();
    let document = literal(document);
    let kind_label = |kind: &str| {
        if kind == document {
            literal(when_document)
        } else {
            literal(otherwise)
        }
    };
    assert_eq!(
        statement("const writeBytes = () => "),
        "new TextEncoder().encode(request.text).length",
        "the browser counts UTF-8 bytes, as `str::len` does"
    );

    // `"id": () => [title, target, approve],` per action the browser can carry out.
    let start = source.find("const presentation = {").unwrap();
    let body = &source[start..];
    let body = &body[body.find('{').unwrap() + 1..body.find("};").unwrap()];
    let presentation: std::collections::BTreeMap<String, Vec<&str>> =
        split_browser_expression(body, ',')
            .into_iter()
            .map(|entry| {
                let (id, expression) = entry.split_once(": () => ").unwrap();
                let list = expression
                    .strip_prefix('[')
                    .unwrap()
                    .strip_suffix(']')
                    .unwrap();
                (literal(id), split_browser_expression(list, ','))
            })
            .collect();

    let evaluate = |expression: &str, request: &Value| -> String {
        split_browser_expression(expression, '+')
            .into_iter()
            .map(|term| match term {
                _ if term.starts_with('"') => literal(term),
                "kind" => kind_label(request["kind"].as_str().unwrap()),
                "writeBytes()" => request["text"].as_str().unwrap().len().to_string(),
                _ => {
                    let field = term.strip_prefix("request.").unwrap();
                    request[field].as_str().unwrap().to_owned()
                }
            })
            .collect()
    };

    let text = "naïve → text".to_owned();
    let mut samples = vec![];
    for id in action_ids()
        .iter()
        .filter(|id| ActionKind::from_id(id).unwrap().is_client_local())
    {
        // The match fails to compile when a client-local action is added without a sample here.
        match ActionKind::from_id(id).unwrap() {
            ActionKind::ClipboardReadText => samples.push(V2Request::ClipboardReadText {}),
            ActionKind::ClipboardWriteText => {
                samples.push(V2Request::ClipboardWriteText { text: text.clone() });
            }
            ActionKind::PickOpen => samples.extend(
                [DocumentKind::Workspace, DocumentKind::WidgetTemplate]
                    .map(|kind| V2Request::PickOpen { kind }),
            ),
            ActionKind::PickSave => {
                samples.extend([DocumentKind::Workspace, DocumentKind::WidgetTemplate].map(
                    |kind| V2Request::PickSave {
                        kind,
                        basename: "layout.toml".into(),
                        text: text.clone(),
                    },
                ))
            }
            ActionKind::OpenUrl => samples.push(V2Request::OpenUrl {
                url: "https://example.com/path?q=1".into(),
            }),
            // Only the desktop opens an editor; the browser leaves the request to it.
            ActionKind::OpenEditor
            | ActionKind::PaneView
            | ActionKind::NotificationShow
            | ActionKind::FeedbackDraft => {
                assert!(!presentation.contains_key(*id), "{id}")
            }
            kind => panic!("{} is not client-local", kind.id()),
        }
    }
    let mut covered = std::collections::BTreeSet::new();
    for request in samples {
        let value = serde_json::to_value(&request).unwrap();
        let id = value["action"].as_str().unwrap().to_owned();
        let prompt = Prompt {
            approval_id: Uuid::new_v4(),
            requester: ActionOrigin::Http,
            request,
            expires_in_ms: 1000,
        };
        let [title, target, approve] = presentation[&id][..] else {
            panic!("{id} has no [title, target, approve] triple");
        };
        assert_eq!(evaluate(title, &value), prompt.title(), "title of {id}");
        assert_eq!(evaluate(target, &value), prompt.target(), "target of {id}");
        assert_eq!(
            evaluate(approve, &value),
            prompt.approval_label(),
            "approve of {id}"
        );
        covered.insert(id);
    }
    assert_eq!(
        covered,
        presentation.keys().cloned().collect(),
        "browser actions without a desktop prompt"
    );

    // `let requester = "default";`, then `if (prompt.requester === "a") requester = "A";`, then
    // `else if (["b", "c"].includes(prompt.requester)) {` with
    // `requester = "Prefix " + (originLabels[prompt.requester] ?? prompt.requester);`.
    let start = source.find("let requester = ").unwrap();
    let block = &source[start..];
    let block = &block[..block.find("byId(\"client-local-requester\")").unwrap()];
    let statements: Vec<&str> = block
        .split([';', '{', '}'])
        .map(str::trim)
        .filter(|statement| !statement.is_empty())
        .collect();
    let [fallback, direct, listed, labelled] = statements[..] else {
        panic!("unexpected requester block {block}");
    };
    let fallback = literal(fallback.strip_prefix("let requester = ").unwrap());
    let (direct, direct_label) = direct
        .strip_prefix("if (prompt.requester === ")
        .unwrap()
        .split_once(") requester = ")
        .unwrap();
    let (direct, direct_label) = (literal(direct), literal(direct_label));
    let listed: Vec<String> = serde_json::from_str(
        listed
            .strip_prefix("else if (")
            .unwrap()
            .strip_suffix(".includes(prompt.requester))")
            .unwrap(),
    )
    .unwrap();
    let prefix = literal(
        labelled
            .strip_prefix("requester = ")
            .unwrap()
            .strip_suffix(" + (originLabels[prompt.requester] ?? prompt.requester)")
            .unwrap(),
    );
    let origin_labels = browser_label_table("/workbench-diagnostics-report.js", "originLabels");
    // The match fails to compile when an origin is added without a row here.
    let every_origin = |origin: ActionOrigin| match origin {
        ActionOrigin::DaemonRpc
        | ActionOrigin::DesktopDeclared
        | ActionOrigin::CliDeclared
        | ActionOrigin::Http
        | ActionOrigin::HumanAuthenticated
        | ActionOrigin::AutomationAuthenticated
        | ActionOrigin::DaemonBackground
        | ActionOrigin::LocalHook => origin,
    };
    for origin in [
        ActionOrigin::DaemonRpc,
        ActionOrigin::DesktopDeclared,
        ActionOrigin::CliDeclared,
        ActionOrigin::Http,
        ActionOrigin::HumanAuthenticated,
        ActionOrigin::AutomationAuthenticated,
        ActionOrigin::DaemonBackground,
        ActionOrigin::LocalHook,
    ]
    .map(every_origin)
    {
        let name = serde_json::to_value(origin).unwrap();
        let name = name.as_str().unwrap();
        let browser = if name == direct {
            direct_label.clone()
        } else if listed.iter().any(|listed| listed == name) {
            prefix.clone() + origin_labels.get(name).map_or(name, String::as_str)
        } else {
            fallback.clone()
        };
        let prompt = Prompt {
            approval_id: Uuid::new_v4(),
            requester: origin,
            request: V2Request::ClipboardReadText {},
            expires_in_ms: 1000,
        };
        assert_eq!(browser, prompt.requester_label(), "requester for {name}");
    }
}

/// The bundled browser modules by name, read through the embedded-asset table.
fn browser_modules() -> Vec<(String, &'static str)> {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/server/web");
    let mut modules: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".js"))
        .map(|name| {
            let (_, bytes) = super::assets::find(&format!("/{name}")).unwrap();
            (name, std::str::from_utf8(bytes).unwrap())
        })
        .collect();
    modules.sort();
    modules
}

/// The byte offset and the arguments of every `name(...)` call in `source`, split at top-level commas.
fn browser_call_arguments<'a>(source: &'a str, name: &str) -> Vec<(usize, Vec<&'a str>)> {
    let call = format!("{name}(");
    source
        .match_indices(&call)
        .filter(|(at, _)| {
            !source[..*at].ends_with(|character: char| {
                character.is_alphanumeric() || "_.$".contains(character)
            })
        })
        .map(|(at, _)| {
            let open = at + call.len();
            let (mut depth, mut quoted, mut escaped) = (1, false, false);
            let close = source[open..]
                .char_indices()
                .find(|(_, character)| {
                    if quoted {
                        match character {
                            _ if escaped => escaped = false,
                            '\\' => escaped = true,
                            '"' => quoted = false,
                            _ => {}
                        }
                        return false;
                    }
                    match character {
                        '"' => quoted = true,
                        '(' | '[' | '{' => depth += 1,
                        ')' | ']' | '}' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
                .unwrap()
                .0;
            (
                at,
                split_browser_expression(&source[open..open + close], ','),
            )
        })
        .collect()
}

/// Every `actionRpc("id", fields, "Key")` in the browser names the reply key the published catalog
/// declares for that action, so a wrong key is caught here rather than as "Unexpected response".
#[test]
fn browser_action_rpc_keys_match_the_catalog() {
    use daedalus_proto::actions_v2::catalog;
    let catalog: std::collections::BTreeMap<String, Value> = catalog()
        .into_iter()
        .map(|definition| (definition.id, definition.output_schema))
        .collect();
    let reply_key = |id: &str| -> String {
        let result = &catalog
            .get(id)
            .unwrap_or_else(|| panic!("{id} is not in the catalog"))["properties"]["result"];
        assert_eq!(
            result["properties"]["type"]["const"], "rpc",
            "{id} replies without an rpc payload"
        );
        let keys: Vec<&String> = result["properties"]["value"]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{id} has more than one reply key"))
            .keys()
            .collect();
        let [key] = keys[..] else {
            panic!("{id} declares reply keys {keys:?}");
        };
        key.clone()
    };
    let literal = |text: &str| serde_json::from_str::<String>(text).ok();
    let modules = browser_modules();

    let mut checked = 0;
    for (module, source) in &modules {
        for (at, arguments) in browser_call_arguments(source, "actionRpc") {
            let line = source[..at].matches('\n').count() + 1;
            let [id, _, key] = arguments[..] else {
                panic!("{module}:{line}: actionRpc takes (id, fields, key): {arguments:?}");
            };
            let key = literal(key)
                .unwrap_or_else(|| panic!("{module}:{line}: reply key {key} is not a literal"));
            // An identifier id is read from `const id = <ternary of literals>;` in the same module, or from the
            // matching argument of every call to the `const wrapper = (..., id, ...) =>` around it.
            let ids: Vec<String> = match literal(id) {
                Some(id) => vec![id],
                None => {
                    let before = &source[..at];
                    let definition = format!("const {id} = ");
                    let wrapper = before.rmatch_indices("const ").find_map(|(at, _)| {
                        let (name, rest) = before[at + 6..].split_once(" = (")?;
                        let parameters = &rest[..rest.find(") =>")?];
                        let position = parameters
                            .split(',')
                            .position(|parameter| parameter.trim().split(' ').next() == Some(id))?;
                        Some((name.to_owned(), position))
                    });
                    if let Some(at) = before.rfind(&definition) {
                        let statement = &before[at + definition.len()..];
                        let statement = &statement[..statement.find(';').unwrap()];
                        // The ids are the literals the expression yields, not those it compares against.
                        let pieces: Vec<&str> = statement.split('"').collect();
                        pieces
                            .iter()
                            .enumerate()
                            .skip(1)
                            .step_by(2)
                            .filter(|(at, _)| {
                                !pieces[at - 1].trim_end().ends_with("===")
                                    && !pieces[at - 1].trim_end().ends_with("!==")
                            })
                            .map(|(_, id)| (*id).to_owned())
                            .collect()
                    } else if let Some((wrapper, position)) = &wrapper {
                        let position = *position;
                        modules
                            .iter()
                            .flat_map(|(module, source)| {
                                browser_call_arguments(source, wrapper).into_iter().map(
                                    move |(at, arguments)| {
                                        literal(arguments[position]).unwrap_or_else(|| {
                                            panic!("{module}@{at}: {wrapper} id is not a literal")
                                        })
                                    },
                                )
                            })
                            .collect()
                    } else {
                        panic!("{module}:{line}: cannot resolve action id {id}");
                    }
                }
            };
            assert!(!ids.is_empty(), "{module}:{line}: no action ids for {id}");
            for id in ids {
                assert_eq!(key, reply_key(&id), "{module}:{line}: reply key for {id}");
                checked += 1;
            }
        }
    }
    assert!(checked >= 20, "only {checked} actionRpc calls found");
}

/// Evaluates a footer condition of `&&`, `||`, parentheses and `preset !== "id"`-style comparisons,
/// with `showWarnings` unset as it is when the widget config leaves it out.
fn browser_footer_condition(expression: &str, preset: &str) -> bool {
    let expression = expression.trim();
    if let Some(inner) = expression
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .filter(|_| split_browser_expression(expression, '|').len() == 1)
        .filter(|_| split_browser_expression(expression, '&').len() == 1)
    {
        return browser_footer_condition(inner, preset);
    }
    let alternatives = split_browser_expression(expression, '|');
    if alternatives.len() > 1 {
        return alternatives
            .into_iter()
            .any(|alternative| browser_footer_condition(alternative, preset));
    }
    let terms = split_browser_expression(expression, '&');
    if terms.len() > 1 {
        return terms
            .into_iter()
            .all(|term| browser_footer_condition(term, preset));
    }
    let (subject, operator, value) = if let Some((subject, value)) = expression.split_once(" !== ")
    {
        (subject, false, value)
    } else if let Some((subject, value)) = expression.split_once(" === ") {
        (subject, true, value)
    } else {
        panic!("unexpected footer condition {expression}");
    };
    match subject {
        "preset" => (preset == serde_json::from_str::<String>(value).unwrap()) == operator,
        // An unset `show_warnings` is `undefined` in the browser: neither `true` nor `false`.
        "showWarnings" => !operator,
        _ => panic!("unexpected footer subject {subject}"),
    }
}

/// The runner footer shows warnings inline, by default, for exactly the presets the desktop does.
/// The Command preset reports no counts on either side, so its default does not reach the footer.
#[test]
fn browser_footer_warning_default_matches_the_runner_presets() {
    use daedalus_proto::RunnerPreset;
    let (_, bytes) = super::assets::find("/workbench-pane-footer.js").unwrap();
    let source = std::str::from_utf8(bytes).unwrap();
    let prefix = "const inline = ";
    let start = source.find(prefix).unwrap() + prefix.len();
    let inline = &source[start..];
    let inline = &inline[..inline.find(';').unwrap()];
    let counts = "const counts = preset === \"command\" ? extra : details;";
    assert!(
        source.contains(counts),
        "the footer moves Command counts aside"
    );
    for preset in RunnerPreset::ALL {
        let shown = browser_footer_condition(inline, preset.id());
        if preset == RunnerPreset::Command {
            assert!(
                !shown,
                "the footer keeps Command warnings out of the summary"
            );
        } else {
            assert_eq!(
                shown,
                preset.shows_warnings_by_default(),
                "default warnings for {}",
                preset.id()
            );
        }
    }
}

#[tokio::test]
#[cfg(unix)]
async fn phase_03_http_commit_requires_same_origin_launch_and_tab() {
    let web = LiveWorkbench::start().await;
    let session = uuid::Uuid::new_v4();
    let path = "/api/v2/actions/changes.commit_all";
    let body=json!({"session_id":session,"request_id":uuid::Uuid::new_v4(),"request":{"action":"changes.commit_all","workspace_id":uuid::Uuid::new_v4(),"pane_id":uuid::Uuid::new_v4(),"revision":"abc","message":"reviewed","confirmed":true}}).to_string();
    for (token, origin) in [
        (web.bearer.as_str(), false),
        ("Bearer human-key", true),
        ("Bearer shared-key", true),
        ("Bearer automation-key", true),
        (web.bearer.as_str(), true),
    ] {
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Authorization", token),
        ];
        if origin {
            headers.push(("Origin", web.routes.origin.as_str()));
        }
        assert_eq!(
            web.request("POST", path, &headers, &body).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    web.routes
        .registry
        .register_browser(session, false)
        .unwrap();
    let reply = web
        .request(
            "POST",
            path,
            &[
                ("Content-Type", "application/json"),
                ("Authorization", web.bearer.as_str()),
                ("Origin", web.routes.origin.as_str()),
            ],
            &body,
        )
        .await;
    assert_eq!(reply.status(), StatusCode::NOT_FOUND, "{}", reply.body());
    web.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn inbox_reads_require_both_web_and_personal_authentication() {
    use crate::persistence::{StateStore, write_json_atomic};
    use crate::server::inbox_reads::digest;

    let directory = TempDir::new().unwrap();
    let state = directory.path().join("state");
    let (events, _) = tokio::sync::broadcast::channel(8);
    let registry = Registry::new_with_state_store(
        Supervisor::with_mode(IsolationMode::PgidFallback),
        ShellIntegration::prepare(directory.path()).unwrap(),
        events,
        Some(StateStore::acquire(state.clone()).unwrap()),
    );
    let workspace_id = registry
        .create_workspace("Inbox".into(), directory.path().into(), Default::default())
        .await
        .unwrap()
        .id;
    let key = format!("dinbox.{}", Uuid::new_v4());
    let policy = state.with_extension("inbox-users.json");
    write_json_atomic(
        &policy,
        &json!({Uuid::new_v4().to_string():digest(&daedalus_proto::rpc::InboxCredential(key.clone()))}),
    )
    .unwrap();
    let router = Routes {
        registry: Arc::new(registry),
        host: "127.0.0.1:44000".into(),
        origin: "http://127.0.0.1:44000".into(),
        token: "launch".into(),
        credentials: Arc::new(Credentials::shared(Some("shared".into()))),
        actions: Arc::new(Semaphore::new(MAX_ACTIONS as usize)),
    };
    let request = |auth: &str, personal: &str, body: Value| {
        Request::post("/api/v2/inbox")
            .header(header::HOST, &router.host)
            .header(header::ORIGIN, &router.origin)
            .header(header::AUTHORIZATION, format!("Bearer {auth}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("X-Daedalus-Inbox", personal)
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    };
    let list = json!({"action":"inbox.read.list", "workspace_id":workspace_id});
    for (auth, personal) in [
        ("launch", ""),
        ("launch", "shared"),
        ("shared", key.as_str()),
    ] {
        assert_eq!(
            router
                .handle(request(auth, personal, list.clone()))
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    let response = router.handle(request("launch", &key, list.clone())).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"revision":0,"receipts":[]})
    );
    let mut forged = list.clone();
    forged["user"] = "forged".into();
    assert_eq!(
        router
            .handle(request("launch", &key, forged))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let mut foreign = list.clone();
    foreign["workspace_id"] = json!(WorkspaceId::new());
    let response = router.handle(request("launch", &key, foreign)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"]["code"],
        "workspace_not_found"
    );
    write_json_atomic(&policy, &json!({})).unwrap();
    assert_eq!(
        router.handle(request("launch", &key, list)).await.status(),
        StatusCode::FORBIDDEN
    );
}
