use super::*;
use daedalus_proto::agent_bus::EventKind;
use daedalus_proto::agent_plan::{TaskAccess, TaskSpec};
use daedalus_proto::{AgentState, ProgramState, ServerEvent};

async fn approve(f: &Fixture, name: &str) -> PaneId {
    let asked = request(f, name, AgentClient::Claude).await;
    let reply = f
        .registry
        .agent_request_start(f.workspace, asked, None, SIZE)
        .await
        .unwrap();
    started(&reply).1[0].pane.unwrap()
}

async fn reconcile(f: &Fixture) {
    f.registry
        .observe_helpers(&ServerEvent::WorkspaceMembershipChanged)
        .await;
}

async fn reports(f: &Fixture) -> Vec<String> {
    f.board()
        .await
        .recent
        .into_iter()
        .filter_map(|event| match event.kind {
            EventKind::Message { to, text, .. } if to == "lead" && text.starts_with("Helper ") => {
                Some(text)
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn attention_and_exit_reach_the_parent_once() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(&f, vec![lead()]).await;
    let id = f.workspace;
    let reg = &f.registry;
    let asked = request(&f, "Docs", AgentClient::Claude).await;
    assert!(reg.helper_links(id).await.unwrap().is_empty());
    let reply = reg
        .agent_request_start(id, asked, None, SIZE)
        .await
        .unwrap();
    let helper = started(&reply).1[0].pane.unwrap();
    let attention = ServerEvent::AgentStateChanged {
        workspace_id: id,
        pane_id: helper,
        state: AgentState::WaitingForApproval,
    };
    reg.observe_helpers(&attention).await;
    reg.observe_helpers(&attention).await;
    let link = reg.helper_links(id).await.unwrap().remove(0);
    assert_eq!(link.status, "attention");
    assert_eq!(link.parent_name, "lead");
    assert_eq!(link.name, "docs");
    assert_eq!(link.helper, helper);
    reg.observe_helper_program(helper, ProgramState::Idle).await;
    assert_eq!(reg.helper_links(id).await.unwrap()[0].status, "running");
    reg.observe_helper_program(helper, ProgramState::Done).await;
    assert_eq!(reg.helper_links(id).await.unwrap()[0].status, "done");
    reg.close_pane(helper).await.unwrap();
    reconcile(&f).await;
    reg.observe_helpers(&ServerEvent::PaneExited {
        pane_id: helper,
        exit_code: Some(0),
    })
    .await;
    reg.observe_helpers(&attention).await;
    assert_eq!(reg.helper_links(id).await.unwrap()[0].status, "exited");
    assert_eq!(
        reports(&f).await,
        [
            format!("Helper docs ({helper}) needs attention."),
            format!("Helper docs ({helper}) exited.")
        ]
    );
    f.close().await;
}

#[tokio::test]
async fn parent_close_only_stops_the_opted_in_helper() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &f,
        vec![lead(), agent("peer", AgentClient::Claude, Place::Shared)],
    )
    .await;
    let id = f.workspace;
    let reg = &f.registry;
    let peer = f
        .board()
        .await
        .participants
        .iter()
        .find(|p| p.name == "peer")
        .unwrap()
        .pane;
    let independent = approve(&f, "Docs").await;
    let dependent = approve(&f, "Review").await;
    let links = reg.helper_links(id).await.unwrap();
    assert!(links.iter().all(|link| !link.stop_with_parent));
    assert!(reg.set_helper_lifetime(id, peer, true).await.is_err());
    reg.set_helper_lifetime(id, dependent, true).await.unwrap();
    reg.close_pane(links[0].parent).await.unwrap();
    reconcile(&f).await;
    reconcile(&f).await;
    let panes = f.agent_panes().await;
    assert!(panes.contains(&independent) && panes.contains(&peer));
    assert!(!panes.contains(&dependent));
    assert!(
        reg.set_helper_lifetime(id, independent, true)
            .await
            .is_err()
    );
    assert_eq!(reg.helper_links(id).await.unwrap()[1].status, "exited");
    f.close().await;
}

#[tokio::test]
async fn reusing_a_requesters_name_cannot_inherit_a_pending_request() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(&f, vec![lead()]).await;
    let id = f.workspace;
    let reg = &f.registry;
    let original = f.board().await.participants[0].pane;
    let asked = request(&f, "Docs", AgentClient::Claude).await;
    reg.close_pane(original).await.unwrap();
    let replacement = reg.agents_start(id, vec![lead()], SIZE).await.unwrap();
    assert_ne!(started(&replacement).1[0].pane.unwrap(), original);
    let reply = reg
        .agent_request_start(id, asked, None, SIZE)
        .await
        .unwrap();
    let helper = started(&reply).1[0].pane.unwrap();
    assert_eq!(reg.helper_links(id).await.unwrap()[0].parent, original);
    assert!(reg.set_helper_lifetime(id, helper, true).await.is_err());
    reg.close_pane(helper).await.unwrap();
    reconcile(&f).await;
    assert!(reports(&f).await.is_empty());
    f.close().await;
}

#[tokio::test]
async fn a_cancelled_writer_keeps_its_hold_and_pane_on_parent_exit() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(&f, vec![lead()]).await;
    let id = f.workspace;
    let reg = &f.registry;
    let helper = approve(&f, "Docs").await;
    reg.set_helper_lifetime(id, helper, true).await.unwrap();
    let plan_id = Uuid::new_v4();
    for command in [
        Command::Create {
            plan_id,
            goal: "Write docs".into(),
            lead: "lead".into(),
            team: vec!["docs".into()],
        },
        Command::Propose {
            plan_id,
            base_revision: 0,
            lead: "lead".into(),
            tasks: vec![TaskSpec {
                id: "patch".into(),
                assignee: "docs".into(),
                goal: "Write docs".into(),
                done_when: "Reviewed".into(),
                dependencies: vec![],
                access: TaskAccess::Write,
                expected_outputs: vec![],
            }],
        },
        Command::Approve {
            plan_id,
            revision: 1,
        },
        Command::Claim {
            plan_id,
            assignee: "docs".into(),
        },
        Command::Cancel {
            plan_id,
            revision: 1,
            reason: "Stop managed work".into(),
        },
    ] {
        reg.agent_plan(id, Some((command, ActionOrigin::HumanAuthenticated)))
            .await
            .unwrap();
    }
    let parent = reg.helper_links(id).await.unwrap()[0].parent;
    reg.close_pane(parent).await.unwrap();
    reconcile(&f).await;
    assert!(f.agent_panes().await.contains(&helper));
    let guard = reg.lock_workspace_lifecycle(id).await.unwrap();
    let (writers, guard) = reg.agent_bus.tracked_writer_panes(id, guard).await.unwrap();
    assert!(writers.contains(&helper));
    drop(guard);
    f.close().await;
}

#[tokio::test]
async fn nested_helpers_follow_only_their_approved_parent() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    let id = f.workspace;
    let reg = &f.registry;
    reg.start_automation();
    crew(&f, vec![lead()]).await;
    let docs = approve(&f, "Docs").await;
    reg.agent_bus(
        id,
        Request::SelectOrchestrator {
            name: "docs".into(),
        },
    )
    .await
    .unwrap();
    reg.agent_bus(
        id,
        Request::RequestAgent {
            from: "docs".into(),
            role: "Review".into(),
            client: AgentClient::Claude,
            model: None,
            reason: "Review docs".into(),
        },
    )
    .await
    .unwrap();
    let asked = f.board().await.agent_requests[0].id;
    let reply = reg
        .agent_request_start(id, asked, None, SIZE)
        .await
        .unwrap();
    let review = started(&reply).1[0].pane.unwrap();
    let links = reg.helper_links(id).await.unwrap();
    assert_eq!(links[0].helper, links[1].parent);
    assert_eq!(links[1].helper, review);
    reg.set_helper_lifetime(id, review, true).await.unwrap();
    reg.close_pane(links[0].parent).await.unwrap();
    assert!(f.agent_panes().await.contains(&docs));
    reg.close_pane(docs).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while reg
            .helper_links(id)
            .await
            .unwrap()
            .iter()
            .any(|link| link.status != "exited")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(f.agent_panes().await.is_empty());
    f.close().await;
}

#[tokio::test]
async fn legacy_request_without_a_pane_starts_independently() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(&f, vec![lead()]).await;
    let id = f.workspace;
    let reg = &f.registry;
    let asked = request(&f, "Docs", AgentClient::Claude).await;
    reg.agent_bus.edit_saved(id, |saved| {
        saved.as_object_mut().unwrap().remove("request_parents");
    });
    let reply = reg
        .agent_request_start(id, asked, None, SIZE)
        .await
        .unwrap();
    assert!(started(&reply).1[0].pane.is_some());
    assert!(reg.helper_links(id).await.unwrap().is_empty());
    f.close().await;
}

#[tokio::test]
async fn a_replacement_pane_does_not_inherit_the_lifetime_setting() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(&f, vec![lead()]).await;
    let id = f.workspace;
    let reg = &f.registry;
    let helper = approve(&f, "Docs").await;
    reg.set_helper_lifetime(id, helper, true).await.unwrap();
    let parent = reg.helper_links(id).await.unwrap()[0].parent;
    reg.close_pane(helper).await.unwrap();
    let replacement = reg
        .agents_start(
            id,
            vec![agent("docs", AgentClient::Claude, Place::Shared)],
            SIZE,
        )
        .await
        .unwrap();
    let replacement = started(&replacement).1[0].pane.unwrap();
    assert!(
        reg.set_helper_lifetime(id, replacement, true)
            .await
            .is_err()
    );
    reg.close_pane(parent).await.unwrap();
    reg.observe_helpers(&ServerEvent::PaneExited {
        pane_id: parent,
        exit_code: Some(0),
    })
    .await;
    reconcile(&f).await;
    assert_eq!(f.agent_panes().await, [replacement]);
    let link = reg.helper_links(id).await.unwrap().remove(0);
    assert_eq!(link.helper, helper);
    assert_eq!(link.status, "exited");
    f.close().await;
}
