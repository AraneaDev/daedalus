//! Typed team actions end to end: a team starts as agent terminals, grows, answers the lead's
//! requests and stops. Fake clients sit on the workspace's `PATH`.
#![cfg(unix)]

use super::send_rpc_result;
use super::typed_workbench::TypedFixture;
use daedalus_proto::actions_v2::{ActionCall, ActionRequest as Action, ActionValue};
use daedalus_proto::agent_bus::{Board, Reply as AgentReply};
use daedalus_proto::agent_team::{
    AgentClient, AgentSpec, KeptWorktree, Permissions, Place, Reply as TeamReply, RoleRow, Team,
    TeamShape,
};
use daedalus_proto::transport::IpcStream;
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload as Reply, WorkspaceId};
use daedalusd::agent_token::AgentKey;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use uuid::Uuid;

const SHARED: &str = "shared-teams-fixture";

/// A workspace whose `PATH` finds a fake `claude` that waits for a minute.
async fn workspace(daemon: &mut TypedFixture) -> WorkspaceId {
    let bin = daemon.directory.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, "#!/bin/sh\nexec sleep 60\n").unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    daemon
        .workspace_with_env(HashMap::from([(
            "PATH".to_owned(),
            format!("{}:/usr/bin:/bin", bin.display()),
        )]))
        .await
}

fn agent(name: &str, orchestrator: bool) -> AgentSpec {
    AgentSpec {
        name: name.into(),
        role: name.into(),
        client: AgentClient::Claude,
        model: None,
        place: Place::Shared,
        permissions: Permissions::ClientDefault,
        orchestrator,
    }
}

async fn team(daemon: &mut TypedFixture, request: Action) -> TeamReply {
    let reply = daemon.rpc(request).await;
    let Reply::AgentTeam(reply) = reply else {
        panic!("expected a team reply, got {reply:?}");
    };
    reply
}

fn started(reply: TeamReply) -> Option<Team> {
    let TeamReply::Started {
        team,
        outcomes,
        goal_error,
        team_error,
    } = reply
    else {
        panic!("expected a start reply, got {reply:?}");
    };
    for outcome in outcomes {
        assert_eq!(outcome.error, None, "{} started", outcome.spec.name);
    }
    assert_eq!(goal_error, None);
    assert_eq!(team_error, None);
    team
}

async fn board(daemon: &mut TypedFixture, workspace_id: WorkspaceId) -> Board {
    let AgentReply::Board(board) = daemon.agent(Action::AgentBoard { workspace_id }).await else {
        panic!("expected a board");
    };
    board
}

#[tokio::test]
async fn typed_team_start_and_stop_open_and_close_agent_terminals() {
    let mut daemon = TypedFixture::start().await;
    let workspace_id = workspace(&mut daemon).await;
    let team_started = started(
        team(
            &mut daemon,
            Action::TeamStart {
                workspace_id,
                name: "Crew".into(),
                agents: vec![agent("lead", true), agent("builder", false)],
                goal: None,
                extra_agents: 2,
                cols: 80,
                rows: 24,
            },
        )
        .await,
    )
    .unwrap();
    assert_eq!(team_started.members, ["lead", "builder"]);
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 2);

    let grown = started(
        team(
            &mut daemon,
            Action::AgentStart {
                workspace_id,
                agents: vec![agent("docs", false)],
                cols: 80,
                rows: 24,
            },
        )
        .await,
    )
    .unwrap();
    assert_eq!(grown.members, ["lead", "builder", "docs"]);
    let on_board = board(&mut daemon, workspace_id).await;
    assert_eq!(on_board.orchestrator.as_deref(), Some("lead"));
    assert_eq!(on_board.participants.len(), 3);
    assert!(on_board.participants.iter().all(|member| member.online));

    let TeamReply::Stopped { outcomes } =
        team(&mut daemon, Action::TeamStop { workspace_id }).await
    else {
        panic!("expected a stop reply");
    };
    assert_eq!(outcomes.len(), 3);
    assert!(
        outcomes
            .iter()
            .all(|outcome| outcome.kept_on_board.is_none())
    );
    assert!(daemon.state(workspace_id).await.panes.is_empty());
    let on_board = board(&mut daemon, workspace_id).await;
    assert!(on_board.participants.is_empty());
    assert_eq!(on_board.team, None);
    daemon.finish().await;
}

#[tokio::test]
async fn typed_agent_requests_are_started_or_declined_by_the_person() {
    let mut daemon = TypedFixture::bind(Some(SHARED), None, None).await;
    daemon.evidence_scenario = Some("typed_agent_requests_are_started_or_declined_by_the_person");
    assert_eq!(
        daemon
            .wire(ClientMessage::Authenticate {
                token: SHARED.into()
            })
            .await
            .unwrap(),
        Reply::Ok
    );
    let workspace_id = workspace(&mut daemon).await;
    started(
        team(
            &mut daemon,
            Action::TeamStart {
                workspace_id,
                name: "Crew".into(),
                agents: vec![agent("lead", true)],
                goal: None,
                extra_agents: 2,
                cols: 80,
                rows: 24,
            },
        )
        .await,
    );

    // The lead's own connection, with the token its pane gets.
    let mut lead = IpcStream::connect(&daemon.directory.path().join("control.sock"))
        .await
        .unwrap();
    let token = AgentKey::from_daemon_token(Some(SHARED))
        .unwrap()
        .token(workspace_id);
    assert_eq!(
        send_rpc_result(&mut lead, 1, ClientMessage::Authenticate { token })
            .await
            .unwrap(),
        Reply::Ok
    );
    let mut next_id = 1;
    let mut as_lead = async |request: Action| {
        next_id += 1;
        send_rpc_result(
            &mut lead,
            next_id,
            ClientMessage::ExecuteActionV2(Box::new(ActionCall {
                request_id: Some(Uuid::new_v4()),
                session_id: Some(Uuid::new_v4()),
                request,
            })),
        )
        .await
    };
    for role in ["Docs", "Tests"] {
        as_lead(Action::AgentRequest {
            workspace_id,
            from: "lead".into(),
            role: role.into(),
            client: AgentClient::Claude,
            model: None,
            reason: "More hands.".into(),
        })
        .await
        .unwrap();
    }
    // The lead cannot answer its own request or stop the team.
    assert!(matches!(
        as_lead(Action::TeamStop { workspace_id }).await,
        Err(ProtoError::Unauthorized(_))
    ));

    let requests = board(&mut daemon, workspace_id).await.agent_requests;
    assert_eq!(requests.len(), 2);
    let status = || Action::AutomationStatus { workspace_id };
    let ActionValue::Automation(pending) = daemon.action(status()).await.unwrap() else {
        panic!()
    };
    assert!(pending.helpers.is_empty());
    let grown = started(
        team(
            &mut daemon,
            Action::AgentRequestStart {
                workspace_id,
                request: requests[0].id,
                agent: None,
                cols: 80,
                rows: 24,
            },
        )
        .await,
    )
    .unwrap();
    assert_eq!(grown.members, ["lead", "docs"]);
    assert_eq!(grown.extra_used, 1);
    assert_eq!(
        team(
            &mut daemon,
            Action::AgentRequestDecline {
                workspace_id,
                request: requests[1].id,
                reason: Some("Not now.".into()),
            },
        )
        .await,
        TeamReply::Declined
    );
    let on_board = board(&mut daemon, workspace_id).await;
    assert!(on_board.agent_requests.is_empty());
    assert_eq!(on_board.participants.len(), 2);

    let ActionValue::Automation(state) = daemon.action(status()).await.unwrap() else {
        panic!()
    };
    let [link] = state.helpers.as_slice() else {
        panic!("expected exactly one approved helper")
    };
    let pane = |name| {
        on_board
            .participants
            .iter()
            .find(|p| p.name == name)
            .unwrap()
            .pane
    };
    assert_eq!(link.parent, pane("lead"));
    assert_eq!(link.helper, pane("docs"));
    assert!(!link.stop_with_parent);
    let lifetime = |helper, stop_with_parent| Action::AutomationLifetime {
        workspace_id,
        helper,
        stop_with_parent,
    };
    assert!(matches!(
        as_lead(lifetime(link.helper, true)).await,
        Err(ProtoError::Unauthorized(_))
    ));
    assert!(daemon.action(lifetime(link.parent, true)).await.is_err());
    for enabled in [true, false] {
        let ActionValue::Automation(updated) =
            daemon.action(lifetime(link.helper, enabled)).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(updated.helpers[0].stop_with_parent, enabled);
    }
    assert!(
        matches!(as_lead(status()).await,Ok(Reply::ActionV2(reply)) if matches!(reply.result,ActionValue::Automation(_)))
    );
    let ActionValue::Rpc(_) = daemon
        .action(Action::TeamStop { workspace_id })
        .await
        .unwrap()
    else {
        panic!("expected a stop reply");
    };
    drop(lead);
    daemon.finish().await;
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[tokio::test]
async fn typed_team_worktrees_are_listed_and_removed() {
    let mut daemon = TypedFixture::start().await;
    git(&daemon.project, &["init", "-q", "-b", "main"]);
    git(
        &daemon.project,
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let workspace_id = workspace(&mut daemon).await;
    let in_worktree = |name: &str| AgentSpec {
        place: Place::Worktree,
        ..agent(name, false)
    };
    started(
        team(
            &mut daemon,
            Action::TeamStart {
                workspace_id,
                name: "Crew".into(),
                agents: vec![
                    in_worktree("builder"),
                    in_worktree("scout"),
                    in_worktree("docs"),
                ],
                goal: None,
                extra_agents: 0,
                cols: 80,
                rows: 24,
            },
        )
        .await,
    );
    let listed = async |daemon: &mut TypedFixture| {
        let TeamReply::Worktrees { worktrees } =
            team(daemon, Action::TeamWorktrees { workspace_id }).await
        else {
            panic!("expected worktrees");
        };
        worktrees
    };
    let worktrees = listed(&mut daemon).await;
    let agents: Vec<_> = worktrees.iter().map(|w| w.agent.as_str()).collect();
    assert_eq!(agents, ["builder", "scout", "docs"]);
    assert!(worktrees.iter().all(|w| w.agent_on_board));
    let [builder, scout, docs] = [0, 1, 2].map(|i| worktrees[i].path.clone());
    std::fs::write(builder.join("notes.txt"), "notes").unwrap();
    std::fs::write(docs.join("draft.txt"), "draft").unwrap();

    // The builder's terminal is closed first; its change was confirmed.
    let removed = team(
        &mut daemon,
        Action::TeamWorktreeRemove {
            workspace_id,
            path: builder.clone(),
            reviewed_worktree: Some((&worktrees[0]).into()),
            confirmed_changes: vec!["notes.txt".into()],
            close_agent: true,
            delete_branch: true,
            confirm_unmerged: false,
        },
    )
    .await;
    assert_eq!(
        removed,
        TeamReply::Removed {
            removed: vec![builder.clone()],
            kept: Vec::new()
        }
    );
    assert!(!builder.exists());
    let branches = std::process::Command::new("git")
        .args(["branch", "--list", "team/*"])
        .current_dir(&daemon.project)
        .output()
        .unwrap();
    let branches = String::from_utf8(branches.stdout).unwrap();
    assert!(!branches.contains("team/builder"), "{branches}");
    assert!(branches.contains("team/scout"), "{branches}");
    assert_eq!(daemon.state(workspace_id).await.panes.len(), 2);

    let TeamReply::Stopped { .. } = team(&mut daemon, Action::TeamStop { workspace_id }).await
    else {
        panic!("expected a stop reply");
    };
    let removed = team(
        &mut daemon,
        Action::TeamWorktreeRemoveClean { workspace_id },
    )
    .await;
    assert_eq!(
        removed,
        TeamReply::Removed {
            removed: vec![scout.clone()],
            kept: vec![KeptWorktree {
                path: docs.clone(),
                reason: "The worktree for docs has uncommitted changes.".into()
            }]
        }
    );
    assert!(!scout.exists());
    let agents: Vec<_> = listed(&mut daemon)
        .await
        .into_iter()
        .map(|w| w.agent)
        .collect();
    assert_eq!(agents, ["docs"]);

    // Closing the workspace keeps the worktree that still has work in it.
    assert_eq!(
        daemon
            .rpc(Action::CloseWorkspace {
                workspace_id,
                compose_down: false,
                remove_worktree: false,
                force_remove_worktree: false,
                remove_clean_team_worktrees: true,
                reviewed_team_worktrees: None,
            })
            .await,
        Reply::Ok
    );
    assert!(docs.join("draft.txt").exists());
    daemon.finish().await;
}

#[tokio::test]
async fn typed_team_shapes_are_saved_and_deleted() {
    let mut daemon = TypedFixture::start().await;
    let TeamReply::Shapes { builtin, saved } = team(&mut daemon, Action::TeamShapes {}).await
    else {
        panic!("expected shapes");
    };
    assert!(!builtin.is_empty());
    assert!(saved.is_empty());

    let shape = TeamShape {
        name: " Pair ".into(),
        rows: vec![RoleRow {
            role: "Builder".into(),
            client: AgentClient::Claude,
            model: None,
            count: 2,
            place: Place::Worktree,
            permissions: Permissions::ClientDefault,
            orchestrator: false,
        }],
    };
    let TeamReply::Shapes { saved, .. } = team(
        &mut daemon,
        Action::TeamShapeSave {
            shape: shape.clone(),
        },
    )
    .await
    else {
        panic!("expected shapes");
    };
    assert_eq!(
        saved,
        [TeamShape {
            name: "Pair".into(),
            ..shape
        }]
    );

    let TeamReply::Shapes { saved, .. } = team(
        &mut daemon,
        Action::TeamShapeDelete {
            name: "Pair".into(),
        },
    )
    .await
    else {
        panic!("expected shapes");
    };
    assert!(saved.is_empty());
    assert_eq!(
        daemon
            .action(Action::TeamShapeDelete {
                name: "Pair".into()
            })
            .await,
        Err(ProtoError::InvalidRequest(
            "There is no saved shape named \"Pair\".".into()
        ))
    );
    daemon.finish().await;
}
