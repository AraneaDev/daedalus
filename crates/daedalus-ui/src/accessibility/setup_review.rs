use super::{SETUP_REVIEW, bounds, editable_field, named};
use accesskit::{Action, ActionData, ActionRequest, Live, Node, NodeId, Role, Toggled, TreeId};
use daedalus_proto::PaneRole;
use daedalus_ui::layout::Rect;
use daedalus_ui::setup_review::{Control, SetupAction, SetupReview, role_label};
use daedalus_ui::state::{ActiveOverlay, AppState};

fn id(review: &SetupReview, c: Control) -> NodeId {
    let offset = match c {
        Control::Command(i) => i as u64,
        Control::Launch(i) => 3 + i as u64,
        Control::Agent => 6,
        Control::Tool => 7,
        Control::Install => 8,
        Control::Guide => 9,
        Control::Dependencies => 10,
        Control::Back => 11,
        Control::Cancel => 12,
        Control::Check => 13,
        Control::Open => 14,
        Control::Details => 15,
    };
    let generation = if matches!(c, Control::Tool | Control::Install | Control::Guide) {
        review.tool_revision() & 0xfffff
    } else {
        0
    };
    NodeId((1 << 57) | ((review.revision() & 0x3fffffff) << 26) | (generation << 6) | offset)
}

pub(super) fn fields(
    review: &SetupReview,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    modal: Rect,
    dpi: f32,
) -> NodeId {
    dialog.set_bounds(bounds(modal));
    let layout = review.layout(modal, dpi);
    let context_id = NodeId(id(review, Control::Open).0 + 41);
    let mut context = named(Role::Label, review.context_label());
    context.set_bounds(bounds(layout.context));
    dialog.push_child(context_id);
    nodes.push((context_id, context));
    for &(c, rect) in &layout.controls {
        let node_id = id(review, c);
        let mut node = match c {
            Control::Command(i) => {
                let mut n = editable_field(
                    &format!("{} command", role_label(PaneRole::ALL[i])),
                    review.command(i),
                    NodeId(node_id.0 + 32),
                    review.selection(i),
                    nodes,
                );
                n.clear_required();
                n.set_description(review.status(i));
                n
            }
            Control::Launch(i) => {
                let mut n = named(
                    Role::CheckBox,
                    format!(
                        "Start {}",
                        role_label(PaneRole::ALL[i]).to_ascii_lowercase()
                    ),
                );
                n.set_toggled(if review.starts_on_open(i) {
                    Toggled::True
                } else {
                    Toggled::False
                });
                n.set_description(review.status(i));
                n.add_action(Action::Click);
                n
            }
            _ => {
                let mut n = named(Role::Button, review.label(c));
                if c == Control::Details {
                    n.set_expanded(review.details_expanded);
                }
                n.add_action(Action::Click);
                n
            }
        };
        if review.enabled(c) {
            node.add_action(Action::Focus);
            if c.in_body() {
                node.add_action(Action::ScrollIntoView);
            }
        } else {
            node.set_disabled();
            node.remove_action(Action::Click);
            node.remove_action(Action::SetValue);
        }
        if let Some(visible) = layout.visible_control(c, rect) {
            node.set_bounds(bounds(visible));
        }
        dialog.push_child(node_id);
        nodes.push((node_id, node));
    }
    if !review.feedback.is_empty() {
        let status_id = NodeId(id(review, Control::Open).0 + 40);
        let mut status = named(Role::Status, &review.feedback);
        status.set_live(Live::Polite);
        status.set_bounds(bounds(layout.feedback));
        dialog.push_child(status_id);
        nodes.push((status_id, status));
    }
    if review.enabled(review.focus) {
        id(review, review.focus)
    } else {
        SETUP_REVIEW
    }
}

pub(crate) fn setup_action(
    state: &mut AppState,
    request: &ActionRequest,
    viewport: Option<(Rect, f32)>,
) -> Option<SetupAction> {
    if request.target_tree != TreeId::ROOT
        || state.active_overlay() != Some(ActiveOverlay::SetupReview)
    {
        return None;
    }
    let review = &mut state.setup_review;
    let control = review
        .ordered_controls()
        .into_iter()
        .find(|c| id(review, *c) == request.target_node && review.enabled(*c))?;
    let action = match request.action {
        Action::Focus => {
            review.set_focus(control);
            SetupAction::None
        }
        Action::ScrollIntoView if control.in_body() => SetupAction::None,
        Action::Click if !matches!(control, Control::Command(_)) => review.activate(control),
        Action::SetValue => {
            let (Control::Command(i), Some(ActionData::Value(value))) = (control, &request.data)
            else {
                return None;
            };
            review.set_value(i, value);
            SetupAction::None
        }
        _ => return None,
    };
    if let Some((modal, dpi)) = viewport {
        review.reveal_control(&review.layout(modal, dpi), control);
    }
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::SetupInspection;

    #[test]
    fn focus_and_scroll_requests_reveal_compact_setup_fields() {
        let mut state = AppState::new();
        state.setup_review.begin(
            "App".into(),
            "/app".into(),
            SetupInspection {
                commands: vec![(PaneRole::Agent, vec!["codex".into()])],
                available: vec!["codex".into()],
                host: "daemon".into(),
                platform: "linux".into(),
                install_commands: None,
                guides: None,
                dependency_install: None,
            },
        );
        let modal = daedalus_ui::setup_review::modal_rect(320., 280., 1.);
        let disclosure = id(&state.setup_review, Control::Details);
        let mut closed_dialog = named(Role::Dialog, "Review setup");
        let mut nodes = Vec::new();
        fields(
            &state.setup_review,
            &mut closed_dialog,
            &mut nodes,
            modal,
            1.,
        );
        assert!(
            nodes
                .iter()
                .any(|(id, node)| *id == disclosure && node.is_expanded() == Some(false))
        );
        assert!(nodes.iter().any(|(_, node)| {
            node.label()
                .is_some_and(|label| label.contains("Daemon host daemon"))
        }));
        assert_eq!(
            setup_action(
                &mut state,
                &ActionRequest {
                    target_tree: TreeId::ROOT,
                    target_node: disclosure,
                    action: Action::Click,
                    data: None,
                },
                Some((modal, 1.))
            ),
            Some(SetupAction::None)
        );
        let runner = id(&state.setup_review, Control::Command(2));
        let tree = |state: &AppState| {
            let mut dialog = named(Role::Dialog, "Review setup");
            let mut nodes = Vec::new();
            let focus = fields(&state.setup_review, &mut dialog, &mut nodes, modal, 1.);
            let get = |id| {
                nodes
                    .iter()
                    .find(|(candidate, _)| *candidate == id)
                    .unwrap()
                    .1
                    .clone()
            };
            (
                focus,
                get(runner),
                get(id(&state.setup_review, Control::Open)),
            )
        };
        let (initial_focus, runner_node, open) = tree(&state);
        assert!(runner_node.bounds().is_none());
        assert!(runner_node.supports_action(Action::ScrollIntoView));
        for action in [Action::ScrollIntoView, Action::Focus] {
            assert_eq!(
                setup_action(
                    &mut state,
                    &ActionRequest {
                        target_tree: TreeId::ROOT,
                        target_node: runner,
                        action,
                        data: None,
                    },
                    Some((modal, 1.))
                ),
                Some(SetupAction::None),
            );
            let (focus, runner_node, open_node) = tree(&state);
            assert_eq!(open_node.label(), Some("Open and start 1 terminal"));
            assert_eq!(open_node.bounds(), open.bounds());
            assert!(runner_node.bounds().is_some());
            assert_eq!(
                focus,
                if action == Action::Focus {
                    runner
                } else {
                    initial_focus
                }
            );
        }
    }

    #[test]
    fn screen_reader_can_edit_role_commands_and_stale_install_requests_are_ignored() {
        let mut state = AppState::new();
        state.setup_review.begin(
            "App".into(),
            "/app".into(),
            SetupInspection {
                commands: vec![(PaneRole::Agent, vec!["codex".into()])],
                available: vec!["npm".into()],
                host: "daemon".into(),
                platform: "linux".into(),
                install_commands: None,
                guides: None,
                dependency_install: None,
            },
        );
        state.setup_review.activate(Control::Details);
        state.setup_review.set_focus(Control::Open);
        let mut dialog = named(Role::Dialog, "Review setup");
        let mut nodes = Vec::new();
        let focus = fields(
            &state.setup_review,
            &mut dialog,
            &mut nodes,
            Rect::new(0., 0., 640., 500.),
            1.,
        );
        assert_eq!(focus, id(&state.setup_review, Control::Open));
        let field = id(&state.setup_review, Control::Command(0));
        assert!(nodes.iter().any(|(id, n)| *id == field
            && n.label() == Some("Coding agent command")
            && n.supports_action(Action::SetValue)));
        let launch = id(&state.setup_review, Control::Launch(0));
        let check_launch = |nodes: &[(NodeId, Node)], toggled| {
            let node = &nodes
                .iter()
                .find(|(node_id, _)| *node_id == launch)
                .unwrap()
                .1;
            assert_eq!(node.role(), Role::CheckBox);
            assert_eq!(node.label(), Some("Start coding agent"));
            assert_eq!(node.toggled(), Some(toggled));
        };
        check_launch(&nodes, Toggled::True);
        let toggle_launch = ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: launch,
            action: Action::Click,
            data: None,
        };
        assert_eq!(
            setup_action(&mut state, &toggle_launch, None),
            Some(SetupAction::None)
        );
        let mut dialog = named(Role::Dialog, "Review setup");
        nodes.clear();
        fields(
            &state.setup_review,
            &mut dialog,
            &mut nodes,
            Rect::new(0., 0., 640., 500.),
            1.,
        );
        check_launch(&nodes, Toggled::False);
        let install = ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: id(&state.setup_review, Control::Install),
            action: Action::Click,
            data: None,
        };
        assert!(matches!(
            setup_action(&mut state, &install, None),
            Some(SetupAction::Install(_))
        ));
        let edit = ActionRequest {
            target_tree: TreeId::ROOT,
            target_node: field,
            action: Action::SetValue,
            data: Some(ActionData::Value("claude".into())),
        };
        assert_eq!(
            setup_action(&mut state, &edit, None),
            Some(SetupAction::None)
        );
        assert_eq!(state.setup_review.command(0), "claude");
        assert_eq!(setup_action(&mut state, &install, None), None);
    }
}
