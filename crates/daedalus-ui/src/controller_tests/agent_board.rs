use super::*;
use daedalus_proto::agent_bus::{ApprovalMode, Board, Request, Task};
use daedalus_ui::agent_board::Action;

#[test]
fn agent_board_approves_the_visible_proposal_and_ignores_retired_replies() {
    let mut workbench = Workbench::new();
    let ws = workspace("Agent review");
    let id = ws.id;
    workbench.app.state.set_workspaces(vec![ws]);
    workbench.app.state.agent_board.supported = true;
    workbench.app.open_agent_board();
    workbench
        .app
        .commit_text("Don’t send this to the terminal".into());
    assert!(workbench.idle());
    workbench.app.poll_agent_board(Instant::now());
    let UiCommand::AgentBoard {
        workspace_id,
        ticket,
        request: Request::Board,
    } = workbench.command()
    else {
        panic!("opening the board must read its snapshot");
    };
    assert_eq!(workspace_id, id);

    let task = Task {
        id: uuid::Uuid::new_v4(),
        from: "lead".into(),
        to: "builder".into(),
        goal: "Check the workspace".into(),
        done_when: "Checks pass".into(),
        artifacts: vec![],
        claimed: false,
    };
    workbench.app.receive_agent_board(
        id,
        ticket,
        Ok(Board {
            orchestrator: Some("lead".into()),
            proposals: vec![task.clone()],
            ..Default::default()
        }),
    );

    let metrics = ViewportMetrics {
        size: winit::dpi::PhysicalSize::new(1450, 840),
        scale_factor: 1.,
        cell: (8., 18.),
    };
    let layout = workbench.app.layout_for(metrics);
    assert!(
        !layout.panes.is_empty(),
        "wide boards keep the terminals visible"
    );
    let board = layout.agent_board.unwrap();
    let approve = board
        .items
        .iter()
        .find(|item| item.action == Some(Action::Approve(task.id)))
        .unwrap()
        .rect;
    workbench.app.pointer.painted_agent_board = Some((id, board));
    workbench.app.pointer.position = (approve.x + 2., approve.y + 2.);
    workbench.app.click_at(metrics);

    let UiCommand::AgentBoard {
        ticket: mutation,
        request: Request::Approve { task: target },
        ..
    } = workbench.command()
    else {
        panic!("clicking Approve must approve the presented proposal");
    };
    assert_eq!(target, task.id);

    workbench
        .app
        .activate_agent_board(Action::Mode(ApprovalMode::AutoStart));
    assert!(workbench.idle());
    workbench
        .app
        .receive_agent_board(id, ticket, Ok(Board::default()));
    assert_eq!(workbench.app.state.agent_board.pending, Some(mutation));
    assert_eq!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .len(),
        1
    );
    workbench.app.receive_agent_board(
        id,
        mutation,
        Ok(Board {
            tasks: vec![task],
            ..Default::default()
        }),
    );
    assert!(
        workbench
            .app
            .state
            .agent_board
            .snapshot
            .as_ref()
            .unwrap()
            .proposals
            .is_empty()
    );

    assert!(matches!(
        workbench.command(),
        UiCommand::AgentBoard {
            request: Request::SetApprovalMode {
                mode: ApprovalMode::AutoStart
            },
            ..
        }
    ));
}
