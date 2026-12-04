use super::{bounds, editable_field, editable_multiline_field, named};
use crate::agent_coordination::BoardScrollRegion;
use accesskit::{
    Action as AccessAction, ActionData, ActionRequest, HasPopup, Live, Node, NodeId, Orientation,
    Role, TreeId,
};
use daedalus_proto::{WorkspaceId, agent_bus::Request};
use daedalus_ui::{
    agent_board::{
        self, Action, Appearance, BoardLayout, BoardScroll, Details, EditorKind, Item, PlanAction,
    },
    layout::{Rect, WorkspaceControl, WorkspaceLayout},
    state::{AppState, ConnectionState},
};
use std::hash::{DefaultHasher, Hash, Hasher};

const BOARD: NodeId = NodeId(28);
const BOARD_TAB: NodeId = NodeId(29);
const EDITOR_FEEDBACK: NodeId = NodeId(32);
const OUTCOME_GROUP: NodeId = NodeId(33);
const GOAL_LEAD_OPTIONS: NodeId = NodeId(34);
const BOARD_FEEDBACK: NodeId = NodeId(35);
const WORKSPACE_TABS: NodeId = NodeId(36);
const TERMINALS_TAB: NodeId = NodeId(37);

fn item_id(
    workspace: WorkspaceId,
    editor_session: Option<uuid::Uuid>,
    index: usize,
    item: &Item,
) -> NodeId {
    let mut hash = DefaultHasher::new();
    workspace.hash(&mut hash);
    editor_session.hash(&mut hash);
    if let Some(action) = &item.action {
        format!("{action:?}").hash(&mut hash);
    } else {
        index.hash(&mut hash);
    }
    NodeId(0x5a00_0000_0000_0000 | (hash.finish() & 0x00ff_ffff_ffff_ffff))
}

fn scrollbars<'a>(
    state: &AppState,
    board: &'a BoardLayout,
) -> impl Iterator<Item = (BoardScrollRegion, NodeId, &'a BoardScroll, Rect)> {
    let panel = &state.agent_board;
    let scope = (
        state.active_workspace_id,
        board.editor_session,
        panel.tab,
        panel.workspace_picker_return.is_some(),
        &panel.plans.view,
        panel.details,
        &panel.filter,
        &panel.inbox_member,
    );
    [
        (BoardScrollRegion::List, board.list_scroll.as_ref()),
        (
            BoardScrollRegion::Inspector,
            board.inspector_scroll.as_ref(),
        ),
    ]
    .into_iter()
    .filter_map(move |(region, scroll)| {
        let scroll = scroll?;
        let (track, _) = scroll.scrollbar?;
        let mut hash = DefaultHasher::new();
        scope.hash(&mut hash);
        region.hash(&mut hash);
        let id = NodeId(0x5b00_0000_0000_0000 | (hash.finish() & 0x00ff_ffff_ffff_ffff));
        Some((region, id, scroll, track))
    })
}

pub(crate) fn scroll_request<'a>(
    state: &AppState,
    layout: &'a WorkspaceLayout,
    request: &ActionRequest,
) -> Option<(BoardScrollRegion, &'a BoardScroll, f32)> {
    if request.target_tree != TreeId::ROOT {
        return None;
    }
    let (region, _, scroll, _) = scrollbars(state, layout.agent_board.as_ref()?)
        .find(|(_, id, _, _)| *id == request.target_node)?;
    let offset = match (request.action, &request.data) {
        (AccessAction::SetValue, Some(ActionData::NumericValue(value))) if value.is_finite() => {
            (*value / 100.).clamp(0., 1.) as f32 * scroll.max_offset
        }
        (AccessAction::Increment | AccessAction::ScrollDown, _) => {
            scroll.offset + scroll.page_step()
        }
        (AccessAction::Decrement | AccessAction::ScrollUp, _) => scroll.offset - scroll.page_step(),
        _ => return None,
    };
    Some((region, scroll, offset))
}

pub(super) fn append(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Option<NodeId> {
    let workspace = state.active_workspace_id?;
    if let Some(toolbar) = layout.workspace_toolbar(scale) {
        let mut tabs = named(Role::TabList, "Workspace views");
        tabs.set_orientation(Orientation::Horizontal);
        for (control, id) in [
            (WorkspaceControl::Terminals, TERMINALS_TAB),
            (WorkspaceControl::AgentBoard, BOARD_TAB),
        ] {
            let mut tab = named(Role::Tab, control.label(state));
            tab.add_action(AccessAction::Click);
            tab.set_selected(control.is_selected_view(layout.agent_board.is_some()));
            tab.set_bounds(bounds(toolbar.rect(control)));
            if control == WorkspaceControl::AgentBoard {
                tab.set_keyboard_shortcut(if cfg!(target_os = "macos") {
                    "Cmd+Shift+G"
                } else {
                    "Ctrl+Shift+G"
                });
            }
            tabs.push_child(id);
            nodes.push((id, tab));
        }
        root.push_child(WORKSPACE_TABS);
        nodes.push((WORKSPACE_TABS, tabs));
    }
    let mut focus = None;
    if let Some(board) = &layout.agent_board {
        let mut node = named(Role::Group, "Agent Board");
        node.set_bounds(bounds(board.bounds));
        let (message, failed) = agent_board::feedback(state).unwrap_or_default();
        let mut feedback = named(if failed { Role::Alert } else { Role::Status }, message);
        feedback.set_live(if failed {
            Live::Assertive
        } else {
            Live::Polite
        });
        if let Some(item) = board
            .items
            .iter()
            .find(|item| matches!(item.appearance, Appearance::BoardFeedback { .. }))
        {
            feedback.set_bounds(bounds(item.visible_rect()));
        }
        node.push_child(BOARD_FEEDBACK);
        nodes.push((BOARD_FEEDBACK, feedback));
        let mut next_editor_run = 1u64 << 63;
        let mut outcome_group = None;
        let mut lead_options = None;
        let has_lead_options = board
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Plan(PlanAction::SelectLead(..)))));
        for (index, item) in board.items.iter().enumerate() {
            if matches!(
                item.appearance,
                Appearance::EditorFeedback
                    | Appearance::AttentionSurface
                    | Appearance::BoardFeedback { .. }
            ) {
                continue;
            }
            let id = item_id(workspace, board.editor_session, index, item);
            if let Some(Action::Field(field, session)) = &item.action
                && let Some(editor) = state
                    .agent_board
                    .editor
                    .as_ref()
                    .filter(|editor| editor.session == *session)
            {
                let value = editor.value(*field);
                let selection = editor.selection_endpoints(*field);
                let mut child = if field.is_multiline() {
                    let mut field_node = editable_multiline_field(
                        field.label(),
                        value,
                        selection,
                        &mut next_editor_run,
                        nodes,
                    );
                    if *field != agent_board::Field::Artifacts {
                        field_node.set_required();
                    }
                    field_node.set_description(
                        "Shift+Enter adds a line. Page Up and Page Down show more lines.",
                    );
                    field_node
                } else {
                    let run = NodeId(id.0 ^ 0x0100_0000_0000_0000);
                    editable_field(field.label(), value, run, selection, nodes)
                };
                child.set_bounds(bounds(item.visible_rect()));
                child.add_action(AccessAction::Focus);
                if item.action == state.agent_board.focused {
                    focus = Some(id);
                }
                node.push_child(id);
                nodes.push((id, child));
                continue;
            }
            let is_outcome = matches!(item.action, Some(Action::SetOutcome(_)));
            let is_lead_option =
                matches!(item.action, Some(Action::Plan(PlanAction::SelectLead(..))));
            let mut child = named(
                if is_outcome {
                    Role::RadioButton
                } else if matches!(item.appearance, Appearance::Checkbox { .. }) {
                    Role::CheckBox
                } else if is_lead_option {
                    Role::ListBoxOption
                } else if item.appearance == Appearance::DisabledPicker
                    || matches!(
                        item.action,
                        Some(Action::Plan(PlanAction::GoalLeadPicker(_)) | Action::InboxPicker)
                    )
                {
                    Role::ComboBox
                } else if item.action.is_some()
                    || matches!(
                        item.appearance,
                        Appearance::DisabledRemove(_) | Appearance::DisabledAttention
                    )
                {
                    Role::Button
                } else if matches!(item.appearance, Appearance::SectionStatus { .. }) {
                    Role::Status
                } else if matches!(
                    item.appearance,
                    Appearance::Title
                        | Appearance::EditorTitle
                        | Appearance::Section
                        | Appearance::ParticipantHeading { .. }
                        | Appearance::AttentionTitle
                        | Appearance::Context
                ) {
                    Role::Heading
                } else {
                    Role::Label
                },
                item.label.clone(),
            );
            child.set_bounds(bounds(item.visible_rect()));
            if matches!(item.appearance, Appearance::SectionStatus { .. }) {
                child.set_live(Live::Polite);
            }
            if let Appearance::DisabledRemove(blocker) = item.appearance {
                child.set_disabled();
                child.set_description(blocker.message());
            }
            if item.appearance == Appearance::DisabledAttention {
                child.set_disabled();
            }
            if item.appearance == Appearance::DisabledPicker {
                child.set_disabled();
                child.set_label("Lead");
                child.set_value(item.label.strip_prefix("Lead · ").unwrap_or(&item.label));
            }
            if let Some(description) = item.description.as_deref() {
                child.set_description(description);
            }
            if let Some(recipient) = item.task_recipient(&state.agent_board) {
                child.set_description(format!("To {recipient}"));
            }
            if let Some(action) = &item.action {
                let disabled = match action {
                    Action::CheckBoard => {
                        !state.agent_board.can_refresh_board()
                            || state.connection != ConnectionState::Connected
                    }
                    Action::Request(Request::List) => {
                        state.agent_board.participant_refresh_pending()
                            || state.connection != ConnectionState::Connected
                    }
                    _ => false,
                };
                if disabled {
                    child.set_disabled();
                } else {
                    child.add_action(AccessAction::Click);
                }
                if let Appearance::Checkbox { checked } = item.appearance {
                    child.set_toggled(checked.into());
                } else if let Action::Mode(mode) = action {
                    let current = state.agent_board.snapshot.as_ref().map(|board| board.mode);
                    let choice = state
                        .agent_board
                        .approval_draft
                        .map(|draft| draft.mode)
                        .or(current);
                    child.set_selected(current == Some(*mode));
                    child.set_toggled((choice == Some(*mode)).into());
                    if item.appearance == Appearance::PendingChoice {
                        child.set_description("Unsaved selection");
                    }
                } else if is_outcome
                    || matches!(action, Action::ActivityType(_))
                    || matches!(
                        action,
                        Action::Plan(
                            PlanAction::ToggleTeammate(..)
                                | PlanAction::SelectAssignee(..)
                                | PlanAction::ConfirmStopped(..)
                        )
                    )
                {
                    child.set_toggled((item.appearance == Appearance::Selected).into());
                } else {
                    child.set_selected(matches!(
                        item.appearance,
                        Appearance::Selected | Appearance::Task { selected: true }
                    ));
                }
                child.add_action(AccessAction::Focus);
                match action {
                    Action::WorkspacePicker => {
                        child.set_label(format!("{} · Switch workspace", item.label));
                        let expanded = state.agent_board.workspace_picker_return.is_some();
                        child.set_expanded(expanded);
                        child.add_action(if expanded {
                            AccessAction::Collapse
                        } else {
                            AccessAction::Expand
                        });
                    }
                    Action::CloseDetails
                        if matches!(state.agent_board.details, Some(Details::Result(_))) =>
                    {
                        child.set_label("Back to Activity");
                    }
                    Action::Edit(EditorKind::Dispatch) => {
                        child.set_description("Send a standalone task to one participant.");
                    }
                    Action::ActivityParticipantPicker => {
                        child.set_label("Activity participant");
                        child.set_value(
                            item.label
                                .strip_prefix("Activity participant · ")
                                .unwrap_or(&item.label),
                        );
                        child.set_has_popup(HasPopup::Listbox);
                        let expanded = state.agent_board.activity_participant_open;
                        child.set_expanded(expanded);
                        child.add_action(if expanded {
                            AccessAction::Collapse
                        } else {
                            AccessAction::Expand
                        });
                    }
                    Action::InboxPicker => {
                        child.set_label("Inbox recipient");
                        if let Some(name) = &state.agent_board.inbox_member {
                            child.set_value(name);
                        }
                        child.set_has_popup(HasPopup::Listbox);
                        let expanded = state.agent_board.inbox_picker_open;
                        child.set_expanded(expanded);
                        child.add_action(if expanded {
                            AccessAction::Collapse
                        } else {
                            AccessAction::Expand
                        });
                    }
                    Action::TaskFilter => {
                        child.set_expanded(state.agent_board.task_filter_open);
                    }
                    Action::Plan(PlanAction::GoalLeadPicker(session)) => {
                        if let Some(editor) = state
                            .agent_board
                            .editor
                            .as_ref()
                            .filter(|editor| editor.session == *session)
                        {
                            child.set_label("Lead");
                            child.set_value(
                                item.label.strip_prefix("Lead · ").unwrap_or(&item.label),
                            );
                            child.set_has_popup(HasPopup::Listbox);
                            child.set_expanded(editor.plan_lead_open);
                            child.add_action(if editor.plan_lead_open {
                                AccessAction::Collapse
                            } else {
                                AccessAction::Expand
                            });
                            if has_lead_options {
                                child.set_controls(vec![GOAL_LEAD_OPTIONS]);
                            }
                        }
                    }
                    Action::ParticipantPicker(field, session) => {
                        if let Some(editor) = state
                            .agent_board
                            .editor
                            .as_ref()
                            .filter(|editor| editor.session == *session)
                        {
                            child.set_expanded(editor.open_participant_picker == Some(*field));
                        }
                    }
                    Action::Lead(name)
                    | Action::Inbox(name)
                    | Action::ParticipantTasks(name)
                    | Action::Edit(EditorKind::Reconnect(name))
                    | Action::Request(Request::Claim { name } | Request::Leave { name }) => {
                        child.set_description(name.clone());
                    }
                    Action::Focus(pane)
                    | Action::Edit(EditorKind::Join(pane) | EditorKind::Rebind { pane, .. }) => {
                        child.set_description(agent_board::pane_name(state, *pane));
                    }
                    _ => {}
                }
                if focus.is_none() && item.action == state.agent_board.focused {
                    focus = Some(id);
                }
            }
            if is_outcome {
                let group = outcome_group.get_or_insert_with(|| {
                    node.push_child(OUTCOME_GROUP);
                    named(Role::RadioGroup, "Outcome")
                });
                group.push_child(id);
            } else if is_lead_option {
                let options = lead_options.get_or_insert_with(|| {
                    node.push_child(GOAL_LEAD_OPTIONS);
                    named(Role::ListBox, "Online leads")
                });
                options.push_child(id);
            } else {
                node.push_child(id);
            }
            nodes.push((id, child));
        }
        if let Some(options) = lead_options {
            nodes.push((GOAL_LEAD_OPTIONS, options));
        }
        if let Some(group) = outcome_group {
            nodes.push((OUTCOME_GROUP, group));
        }
        if state.agent_board.workspace == Some(workspace)
            && board.editor_session.is_some()
            && let Some((message, failed)) = state.agent_board.editor_feedback()
        {
            let mut feedback = named(if failed { Role::Alert } else { Role::Status }, message);
            feedback.set_live(if failed {
                Live::Assertive
            } else {
                Live::Polite
            });
            node.push_child(EDITOR_FEEDBACK);
            nodes.push((EDITOR_FEEDBACK, feedback));
        }
        for (region, id, scroll, track) in scrollbars(state, board) {
            let mut scrollbar = named(
                Role::ScrollBar,
                match region {
                    BoardScrollRegion::List => "Agent Board list",
                    BoardScrollRegion::Inspector => "Agent Board details",
                },
            );
            scrollbar.set_bounds(bounds(track));
            scrollbar.set_orientation(Orientation::Vertical);
            scrollbar.set_min_numeric_value(0.);
            scrollbar.set_max_numeric_value(100.);
            scrollbar.set_numeric_value(100. * f64::from(scroll.offset / scroll.max_offset));
            scrollbar.set_numeric_value_step(
                100. * f64::from((scroll.page_step() / scroll.max_offset).min(1.)),
            );
            for action in [
                AccessAction::SetValue,
                AccessAction::Increment,
                AccessAction::Decrement,
                AccessAction::ScrollUp,
                AccessAction::ScrollDown,
            ] {
                scrollbar.add_action(action);
            }
            node.push_child(id);
            nodes.push((id, scrollbar));
        }
        root.push_child(BOARD);
        nodes.push((BOARD, node));
        if focus.is_none() {
            focus = board
                .items
                .iter()
                .enumerate()
                .find(|(_, item)| item.action.is_some())
                .map(|(index, item)| item_id(workspace, board.editor_session, index, item));
        }
    }
    focus
}

pub(super) fn action(
    state: &AppState,
    layout: &WorkspaceLayout,
    request: &ActionRequest,
) -> Option<Action> {
    if request.target_tree != TreeId::ROOT {
        return None;
    }
    let destination = if layout.agent_board.is_some() {
        TERMINALS_TAB
    } else {
        BOARD_TAB
    };
    if layout.workspace_header.is_some()
        && state.active_workspace_id.is_some()
        && request.target_node == destination
        && request.action == AccessAction::Click
    {
        return Some(Action::Toggle);
    }
    let board = layout.agent_board.as_ref()?;
    let workspace = state.active_workspace_id?;
    let item = board.items.iter().enumerate().find_map(|(index, item)| {
        (item_id(workspace, board.editor_session, index, item) == request.target_node)
            .then_some(item)
    })?;
    match (&item.action, request.action, request.data.as_ref()) {
        (
            Some(Action::Field(field, session)),
            AccessAction::SetValue,
            Some(ActionData::Value(text)),
        ) => {
            let text = field.filter_input(text).unwrap_or_default();
            Some(Action::SetField(*field, *session, text))
        }
        (
            Some(action @ Action::Plan(PlanAction::GoalLeadPicker(session))),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => state
            .agent_board
            .editor
            .as_ref()
            .is_some_and(|editor| {
                editor.session == *session
                    && editor.plan_lead_open == (desired == AccessAction::Collapse)
            })
            .then(|| action.clone()),
        (
            Some(Action::WorkspacePicker),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => (state.agent_board.workspace_picker_return.is_some()
            == (desired == AccessAction::Collapse))
            .then_some(Action::WorkspacePicker),
        (
            Some(Action::InboxPicker),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => (state.agent_board.inbox_picker_open == (desired == AccessAction::Collapse))
            .then_some(Action::InboxPicker),
        (
            Some(Action::ActivityParticipantPicker),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => (state.agent_board.activity_participant_open == (desired == AccessAction::Collapse))
            .then_some(Action::ActivityParticipantPicker),
        (action, AccessAction::Click | AccessAction::Focus, _) => action.clone(),
        _ => None,
    }
}
