use super::{bounds, editable_field, editable_multiline_field, named};
use crate::agent_coordination::BoardScrollRegion;
use accesskit::{
    Action as AccessAction, ActionData, ActionRequest, HasPopup, Live, Node, NodeId, Orientation,
    Role, TreeId,
};
use daedalus_proto::{WorkspaceId, agent_bus::Request, agent_team, board_copy};
use daedalus_ui::{
    agent_board::{
        self, Action, Appearance, BoardLayout, BoardScroll, ComposeBox, EditorKind, Item,
        PlanAction, Region, RequestAction, TeamAction, WorktreeAction,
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
const POPOVER_GROUP: NodeId = NodeId(44);
const AGENT_MENU: NodeId = NodeId(45);
/// The named groups the board's regions read as, in keyboard order. 38 is the Stop
/// workspace control, so the groups start after it.
/// Marks an agent card's group id apart from the card control's own id.
const CARD_GROUP_BIT: u64 = 1 << 62;

const REGION_GROUPS: [(Region, NodeId); 5] = [
    (Region::NeedsYou, NodeId(43)),
    (Region::Team, NodeId(39)),
    (Region::Work, NodeId(40)),
    (Region::Conversation, NodeId(41)),
    (Region::Drawer, NodeId(42)),
];

fn item_id(
    workspace: WorkspaceId,
    editor_session: Option<uuid::Uuid>,
    index: usize,
    item: &Item,
    occurrence: usize,
) -> NodeId {
    let mut hash = DefaultHasher::new();
    workspace.hash(&mut hash);
    editor_session.hash(&mut hash);
    if let Some(action) = &item.action {
        format!("{action:?}").hash(&mut hash);
        // The same action can show in two regions, such as an agent's Details in Team and
        // the matching filter in Conversation; later copies get their own node.
        if occurrence > 0 {
            occurrence.hash(&mut hash);
        }
    } else {
        index.hash(&mut hash);
    }
    NodeId(0x5a00_0000_0000_0000 | (hash.finish() & 0x00ff_ffff_ffff_ffff))
}

/// Each item's node id, in item order.
fn item_ids(workspace: WorkspaceId, board: &BoardLayout) -> Vec<NodeId> {
    let mut seen: Vec<(&Action, usize)> = Vec::new();
    board
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let occurrence = item.action.as_ref().map_or(0, |action| {
                match seen.iter_mut().find(|(other, _)| *other == action) {
                    Some((_, count)) => {
                        *count += 1;
                        *count
                    }
                    None => {
                        seen.push((action, 0));
                        0
                    }
                }
            });
            item_id(workspace, board.editor_session, index, item, occurrence)
        })
        .collect()
}

fn scrollbars<'a>(
    state: &AppState,
    board: &'a BoardLayout,
) -> impl Iterator<Item = (BoardScrollRegion, NodeId, &'a BoardScroll, Rect)> {
    let panel = &state.agent_board;
    let scope = (
        state.active_workspace_id,
        board.editor_session,
        panel.workspace_picker_return.is_some(),
        &panel.plans.view,
        panel.details,
        &panel.work_filter,
        &panel.conversation.agent,
    );
    BoardScrollRegion::ALL
        .into_iter()
        .filter_map(move |region| {
            let scroll = region.scroll(board)?;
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

fn set_disclosure(node: &mut Node, expanded: bool) {
    node.set_expanded(expanded);
    node.add_action(if expanded {
        AccessAction::Collapse
    } else {
        AccessAction::Expand
    });
}

fn workspace_tabs(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) {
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
}

fn editor_field_node(
    field: agent_board::Field,
    editor: &agent_board::Editor,
    id: NodeId,
    item: &Item,
    next_editor_run: &mut u64,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Node {
    let value = editor.value(field);
    let selection = editor.selection_endpoints(field);
    let mut child = if field.is_multiline() {
        let mut field_node =
            editable_multiline_field(field.label(), value, selection, next_editor_run, nodes);
        if field != agent_board::Field::Artifacts {
            field_node.set_required();
        }
        field_node
            .set_description("Shift+Enter adds a line. Page Up and Page Down show more lines.");
        field_node
    } else {
        let run = NodeId(id.0 ^ 0x0100_0000_0000_0000);
        editable_field(field.label(), value, run, selection, nodes)
    };
    child.set_bounds(bounds(item.visible_rect()));
    child.add_action(AccessAction::Focus);
    child
}

fn describe_action(
    child: &mut Node,
    action: &Action,
    item: &Item,
    state: &AppState,
    has_lead_options: bool,
) {
    match action {
        Action::WorkspacePicker => {
            child.set_label(format!("{} · Switch workspace", item.label));
            let expanded = state.agent_board.workspace_picker_return.is_some();
            set_disclosure(child, expanded);
        }
        Action::Edit(EditorKind::Dispatch) => {
            child.set_description(board_copy::DISPATCH_DESCRIPTION);
        }
        Action::ConversationAgentPicker => {
            child.set_label(board_copy::AGENT_PICKER);
            child.set_value(
                item.label
                    .strip_prefix(&format!("{} · ", board_copy::AGENT_PICKER))
                    .unwrap_or(&item.label),
            );
            child.set_has_popup(HasPopup::Listbox);
            let expanded = state.agent_board.agent_picker_open;
            set_disclosure(child, expanded);
        }
        Action::Plan(PlanAction::GoalLeadPicker(session)) => {
            if let Some(editor) = state
                .agent_board
                .editor
                .as_ref()
                .filter(|editor| editor.session == *session)
            {
                child.set_label("Lead");
                child.set_value(item.label.strip_prefix("Lead · ").unwrap_or(&item.label));
                child.set_has_popup(HasPopup::Listbox);
                set_disclosure(child, editor.plan_lead_open);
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
        Action::Team(TeamAction::Picker(which)) => {
            if let Some((caption, value)) = item.label.split_once(" · ") {
                child.set_label(caption);
                child.set_value(value);
            }
            child.set_has_popup(HasPopup::Listbox);
            let expanded = state
                .agent_board
                .team_draft
                .as_ref()
                .is_some_and(|draft| draft.picker == Some(*which));
            set_disclosure(child, expanded);
        }
        Action::OpenDrawer(agent_board::Drawer::Agent(name)) => {
            child.set_description(name.clone());
        }
        Action::AgentMenu(name) => {
            child.set_description(name.clone());
            child.set_has_popup(HasPopup::Menu);
            set_disclosure(
                child,
                state.agent_board.more_actions_open.as_ref() == Some(name),
            );
        }
        Action::Worktree(WorktreeAction::Toggle) => {
            set_disclosure(child, state.agent_board.worktrees_open);
        }
        // A worktree's buttons name the worktree they act on.
        Action::Worktree(WorktreeAction::Remove(path) | WorktreeAction::CopyPath(path)) => {
            child.set_description(agent_team::worktree_path(path));
            if matches!(action, Action::Worktree(WorktreeAction::Remove(_))) {
                child.set_has_popup(HasPopup::Dialog);
                set_disclosure(
                    child,
                    state.agent_board.popover == Some(agent_board::Popover::RemoveWorktree)
                        && state
                            .agent_board
                            .worktree_removal
                            .as_ref()
                            .is_some_and(|removal| removal.reviewed.path == *path),
                );
            }
        }
        Action::Popover(Some(popover)) => {
            child.set_has_popup(match popover {
                agent_board::Popover::Policy
                | agent_board::Popover::StopTeam
                | agent_board::Popover::RemoveWorktree => HasPopup::Dialog,
                agent_board::Popover::MoreActions => HasPopup::Menu,
            });
            set_disclosure(child, state.agent_board.popover == Some(*popover));
        }
        Action::Team(TeamAction::ConfirmStop(true)) => {
            child.set_has_popup(HasPopup::Dialog);
            set_disclosure(
                child,
                state.agent_board.popover == Some(agent_board::Popover::StopTeam),
            );
        }
        Action::Lead(name)
        | Action::SetNudges { name, .. }
        | Action::Edit(EditorKind::Reconnect(name))
        | Action::ConfirmLeave(Some(name))
        | Action::Request(Request::Claim { name } | Request::Leave { name }) => {
            child.set_description(name.clone());
        }
        // A result card's buttons name the result they act on.
        Action::ResultDetails(sequence) | Action::FollowUp(sequence) => {
            if let Some(daedalus_proto::agent_bus::EventKind::TaskFinished {
                name, outcome, ..
            }) = agent_board::result_event(&state.agent_board, *sequence)
            {
                child.set_description(board_copy::result_owner(*outcome, name));
            }
        }
        Action::Focus(pane)
        | Action::Edit(EditorKind::Join(pane) | EditorKind::Rebind { pane, .. }) => {
            child.set_description(agent_board::pane_name(state, *pane));
        }
        _ => {}
    }
}

/// Whether a conversation item is part of the feed rather than its filters or the box.
fn is_feed_entry(item: &Item) -> bool {
    matches!(
        item.appearance,
        Appearance::MessageMeta
            | Appearance::MessageBody
            | Appearance::FoldLine
            | Appearance::BoardMeta
            | Appearance::BoardMetaWrapped { .. }
    ) || matches!(
        item.action,
        Some(Action::ToggleFold(_) | Action::CopyBrief(_) | Action::Edit(EditorKind::Brief(_)))
    )
}

/// The feed's log node, made when the first entry joins it. New entries are announced
/// politely, so they wait for the person to finish what they are reading.
fn feed_log<'a>(
    feed: &'a mut Option<(NodeId, Node)>,
    board: &mut Node,
    groups: &mut [(Region, NodeId, Node)],
    workspace: WorkspaceId,
) -> &'a mut Node {
    &mut feed
        .get_or_insert_with(|| {
            let mut hash = DefaultHasher::new();
            workspace.hash(&mut hash);
            "conversation feed".hash(&mut hash);
            let id = NodeId(0x5c00_0000_0000_0000 | (hash.finish() & 0x00ff_ffff_ffff_ffff));
            parent(board, groups, Region::Conversation).push_child(id);
            let mut log = named(Role::Log, Region::Conversation.label());
            log.set_live(Live::Polite);
            (id, log)
        })
        .1
}

fn feedback_node(message: &str, failed: bool) -> Node {
    let mut feedback = named(if failed { Role::Alert } else { Role::Status }, message);
    feedback.set_live(if failed {
        Live::Assertive
    } else {
        Live::Polite
    });
    feedback
}

fn item_role(item: &Item, is_outcome: bool, is_lead_option: bool) -> Role {
    if is_outcome {
        Role::RadioButton
    } else if matches!(item.appearance, Appearance::Checkbox { .. }) {
        Role::CheckBox
    } else if is_lead_option {
        Role::ListBoxOption
    } else if item.appearance == Appearance::DisabledPicker
        || matches!(
            item.action,
            Some(Action::Plan(PlanAction::GoalLeadPicker(_)) | Action::ConversationAgentPicker)
        )
    {
        Role::ComboBox
    } else if item.appearance == Appearance::Menu {
        Role::MenuItem
    } else if item.action.is_some()
        || matches!(
            item.appearance,
            Appearance::DisabledRemove(_) | Appearance::DisabledAttention
        )
    {
        Role::Button
    } else if matches!(item.appearance, Appearance::SectionStatus { failed: true }) {
        Role::Alert
    } else if matches!(item.appearance, Appearance::SectionStatus { .. }) {
        Role::Status
    } else if matches!(
        item.appearance,
        Appearance::Title
            | Appearance::EditorTitle
            | Appearance::Section
            | Appearance::ColumnHeading
            | Appearance::AttentionTitle
            | Appearance::Context
            | Appearance::DrawerTitle
    ) {
        Role::Heading
    } else {
        Role::Label
    }
}

fn apply_action_state(
    child: &mut Node,
    action: &Action,
    item: &Item,
    state: &AppState,
    is_outcome: bool,
) {
    let disabled = match action {
        Action::CheckBoard => {
            !state.agent_board.can_refresh_board() || state.connection != ConnectionState::Connected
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
        || matches!(action, Action::Conversation(filter)
            if filter.agent == state.agent_board.conversation.agent)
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
            Appearance::Selected
                | Appearance::Task { selected: true }
                | Appearance::AgentCard { selected: true }
        ));
    }
    child.add_action(AccessAction::Focus);
}

fn board_scrollbar_node(region: BoardScrollRegion, scroll: &BoardScroll, track: Rect) -> Node {
    let mut scrollbar = named(
        Role::ScrollBar,
        match region {
            BoardScrollRegion::NeedsYou => "Agent Board needs you",
            BoardScrollRegion::Team => "Agent Board team",
            BoardScrollRegion::Work => "Agent Board work",
            BoardScrollRegion::Conversation => "Agent Board conversation",
            BoardScrollRegion::Drawer => "Agent Board details",
        },
    );
    scrollbar.set_bounds(bounds(track));
    scrollbar.set_orientation(Orientation::Vertical);
    scrollbar.set_min_numeric_value(0.);
    scrollbar.set_max_numeric_value(100.);
    scrollbar.set_numeric_value(100. * f64::from(scroll.offset / scroll.max_offset));
    scrollbar
        .set_numeric_value_step(100. * f64::from((scroll.page_step() / scroll.max_offset).min(1.)));
    for action in [
        AccessAction::SetValue,
        AccessAction::Increment,
        AccessAction::Decrement,
        AccessAction::ScrollUp,
        AccessAction::ScrollDown,
    ] {
        scrollbar.add_action(action);
    }
    scrollbar
}

/// The node an item in `region` belongs under: its region's group, or the board itself
/// for the header.
fn parent<'a>(
    board: &'a mut Node,
    groups: &'a mut [(Region, NodeId, Node)],
    region: Region,
) -> &'a mut Node {
    match groups.iter_mut().find(|(group, _, _)| *group == region) {
        Some((_, _, node)) => node,
        None => board,
    }
}

pub(super) fn append(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
    root: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Option<NodeId> {
    let workspace = state.active_workspace_id?;
    workspace_tabs(state, layout, scale, root, nodes);
    let mut focus = None;
    if let Some(board) = &layout.agent_board {
        let mut node = named(Role::Group, "Agent Board");
        node.set_bounds(bounds(board.bounds));
        let (message, failed) = agent_board::feedback(state).unwrap_or_default();
        let mut feedback = feedback_node(message, failed);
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
        let mut popover_group: Option<Node> = None;
        let mut agent_menu: Option<Node> = None;
        let has_lead_options = board
            .items
            .iter()
            .any(|item| matches!(item.action, Some(Action::Plan(PlanAction::SelectLead(..)))));
        // Regions read as named groups; the drawer as a dialog named by its title.
        let mut groups: Vec<(Region, NodeId, Node)> = REGION_GROUPS
            .into_iter()
            .filter_map(|(region, id)| {
                let rect = board.regions.rect(region)?;
                let mut group = if region == Region::Drawer {
                    let in_drawer = |item: &&Item| {
                        item.action.is_none()
                            && !item.label.is_empty()
                            && board.region_of(item) == Region::Drawer
                    };
                    let title = board
                        .items
                        .iter()
                        .filter(in_drawer)
                        .find(|item| item.appearance == Appearance::DrawerTitle)
                        .or_else(|| board.items.iter().find(in_drawer))
                        .map_or(region.label(), |item| item.label.as_str());
                    named(Role::Dialog, title)
                } else {
                    named(Role::Group, region.label())
                };
                group.set_bounds(bounds(rect));
                Some((region, id, group))
            })
            .collect();
        let ids = item_ids(workspace, board);
        let mut feed: Option<(NodeId, Node)> = None;
        // Each agent card reads as a group named for the agent, holding the card's controls.
        let mut cards: Vec<(Rect, NodeId, Node)> = Vec::new();
        for (index, item) in board.items.iter().enumerate() {
            if matches!(
                item.appearance,
                Appearance::EditorFeedback
                    | Appearance::AttentionSurface
                    | Appearance::BoardFeedback { .. }
                    | Appearance::Popover
            ) {
                continue;
            }
            let id = ids[index];
            if let Some(Action::Field(field, session)) = &item.action
                && let Some(editor) = state
                    .agent_board
                    .editor
                    .as_ref()
                    .filter(|editor| editor.session == *session)
            {
                let child =
                    editor_field_node(*field, editor, id, item, &mut next_editor_run, nodes);
                if item.action == state.agent_board.focused {
                    focus = Some(id);
                }
                parent(&mut node, &mut groups, board.region_of(item)).push_child(id);
                nodes.push((id, child));
                continue;
            }
            if let Some(which) = item.action.as_ref().and_then(ComposeBox::of) {
                let panel = &state.agent_board;
                let run = NodeId(id.0 ^ 0x0100_0000_0000_0000);
                let (name, value, placeholder) = match which {
                    ComposeBox::Conversation => (
                        board_copy::COMPOSE_LABEL,
                        panel.conversation_draft.as_str(),
                        board_copy::COMPOSE_PLACEHOLDER,
                    ),
                    ComposeBox::Thread => (
                        item.label.as_str(),
                        panel.thread_draft.as_str(),
                        item.label.as_str(),
                    ),
                    ComposeBox::Team(field) => {
                        (field.label(), panel.compose_value(which), field.label())
                    }
                    ComposeBox::Decline => (
                        agent_team::DECLINE_REASON,
                        panel.compose_value(which),
                        agent_team::DECLINE_REASON,
                    ),
                };
                let mut child =
                    editable_field(name, value, run, panel.compose_selection(which), nodes);
                child.set_placeholder(placeholder);
                child.set_bounds(bounds(item.visible_rect()));
                child.add_action(AccessAction::Focus);
                if item.action == panel.focused {
                    focus = Some(id);
                }
                parent(&mut node, &mut groups, board.region_of(item)).push_child(id);
                nodes.push((id, child));
                continue;
            }
            let is_outcome = matches!(item.action, Some(Action::SetOutcome(_)));
            let is_lead_option =
                matches!(item.action, Some(Action::Plan(PlanAction::SelectLead(..))));
            let result_card = matches!(item.appearance, Appearance::ResultCard { .. });
            let mut child = named(
                if result_card {
                    Role::Group
                } else {
                    item_role(item, is_outcome, is_lead_option)
                },
                item.label.clone(),
            );
            child.set_bounds(bounds(item.visible_rect()));
            // A failure interrupts; progress waits its turn.
            match item.appearance {
                Appearance::SectionStatus { failed: true } => child.set_live(Live::Assertive),
                Appearance::SectionStatus { failed: false } => child.set_live(Live::Polite),
                _ => {}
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
                apply_action_state(&mut child, action, item, state, is_outcome);
                describe_action(&mut child, action, item, state, has_lead_options);
                if focus.is_none() && item.action == state.agent_board.focused {
                    focus = Some(id);
                }
            }
            let region = board.region_of(item);
            // A header popover reads as its own dialog or menu; the agent drawer's menu
            // items as a menu inside the drawer.
            let in_popover = board
                .popover
                .is_some_and(|rect| rect.contains(item.rect.x + 0.5, item.rect.y + 0.5));
            let menu_item = region == Region::Drawer
                && (matches!(
                    item.appearance,
                    Appearance::Menu | Appearance::DisabledRemove(_)
                ) || matches!(item.action, Some(Action::ConfirmLeave(Some(_)))));
            if menu_item {
                child.set_role(Role::MenuItem);
            }
            if in_popover || menu_item {
                let (menu, container) = if in_popover {
                    (&mut popover_group, POPOVER_GROUP)
                } else {
                    (&mut agent_menu, AGENT_MENU)
                };
                menu.get_or_insert_with(|| {
                    if in_popover {
                        node.push_child(container);
                        // Each confirmation is a dialog, as its opener announces, named by
                        // its title; only the header's overflow is a menu.
                        match state.agent_board.popover {
                            Some(agent_board::Popover::Policy) => {
                                named(Role::Dialog, board_copy::POLICY_TITLE)
                            }
                            Some(agent_board::Popover::StopTeam) => {
                                named(Role::Dialog, agent_team::STOP_TEAM_TITLE)
                            }
                            Some(agent_board::Popover::RemoveWorktree) => named(
                                Role::Dialog,
                                popover_title(board).unwrap_or(agent_team::REMOVE),
                            ),
                            Some(agent_board::Popover::MoreActions) | None => {
                                named(Role::Menu, board_copy::MORE_ACTIONS)
                            }
                        }
                    } else {
                        parent(&mut node, &mut groups, region).push_child(container);
                        named(Role::Menu, board_copy::MORE_ACTIONS)
                    }
                })
                .push_child(id);
                nodes.push((id, child));
                continue;
            }
            let in_card = cards.iter_mut().rev().find(|(rect, _, _)| {
                rect.contains(item.rect.x + 0.5, item.rect.y + 0.5)
                    && matches!(region, Region::Team | Region::Conversation)
            });
            if let Some((_, _, card)) = in_card {
                card.push_child(id);
            } else if result_card {
                // A result reads as a group holding its pill, goal, lines and buttons.
                feed_log(&mut feed, &mut node, &mut groups, workspace).push_child(id);
                cards.push((item.rect, id, child));
                continue;
            } else if region == Region::Conversation && is_feed_entry(item) {
                feed_log(&mut feed, &mut node, &mut groups, workspace).push_child(id);
            } else if is_outcome {
                let group = outcome_group.get_or_insert_with(|| {
                    parent(&mut node, &mut groups, region).push_child(OUTCOME_GROUP);
                    named(Role::RadioGroup, "Outcome")
                });
                group.push_child(id);
            } else if is_lead_option {
                let options = lead_options.get_or_insert_with(|| {
                    parent(&mut node, &mut groups, region).push_child(GOAL_LEAD_OPTIONS);
                    named(Role::ListBox, "Online leads")
                });
                options.push_child(id);
            } else if let Appearance::AgentCard { .. } = item.appearance {
                let group_id = NodeId(id.0 ^ CARD_GROUP_BIT);
                let mut group = named(
                    Role::Group,
                    item.description
                        .clone()
                        .unwrap_or_else(|| item.label.clone()),
                );
                group.set_bounds(bounds(item.visible_rect()));
                group.push_child(id);
                parent(&mut node, &mut groups, region).push_child(group_id);
                cards.push((item.rect, group_id, group));
            } else {
                parent(&mut node, &mut groups, region).push_child(id);
            }
            nodes.push((id, child));
        }
        for (_, id, card) in cards {
            nodes.push((id, card));
        }
        if let Some((id, log)) = feed {
            nodes.push((id, log));
        }
        for (_, id, group) in groups {
            node.push_child(id);
            nodes.push((id, group));
        }
        if let Some(options) = lead_options {
            nodes.push((GOAL_LEAD_OPTIONS, options));
        }
        if let Some(group) = outcome_group {
            nodes.push((OUTCOME_GROUP, group));
        }
        if let Some(mut group) = popover_group {
            if let Some(rect) = board.popover {
                group.set_bounds(bounds(rect));
            }
            nodes.push((POPOVER_GROUP, group));
        }
        if let Some(menu) = agent_menu {
            nodes.push((AGENT_MENU, menu));
        }
        if state.agent_board.workspace == Some(workspace)
            && board.editor_session.is_some()
            && let Some((message, failed)) = state.agent_board.editor_feedback()
        {
            node.push_child(EDITOR_FEEDBACK);
            nodes.push((EDITOR_FEEDBACK, feedback_node(message, failed)));
        }
        for (region, id, scroll, track) in scrollbars(state, board) {
            node.push_child(id);
            nodes.push((id, board_scrollbar_node(region, scroll, track)));
        }
        root.push_child(BOARD);
        nodes.push((BOARD, node));
        if focus.is_none() {
            focus = board
                .items
                .iter()
                .zip(item_ids(workspace, board))
                .find(|(item, _)| item.action.is_some())
                .map(|(_, id)| id);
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
    let item = board
        .items
        .iter()
        .zip(item_ids(workspace, board))
        .find_map(|(item, id)| (id == request.target_node).then_some(item))?;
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
        (Some(Action::ComposeField), AccessAction::SetValue, Some(ActionData::Value(text))) => {
            Some(Action::SetCompose(text.to_string()))
        }
        (Some(Action::ThreadField), AccessAction::SetValue, Some(ActionData::Value(text))) => {
            Some(Action::SetThread(text.to_string()))
        }
        (
            Some(Action::Team(TeamAction::Field(field))),
            AccessAction::SetValue,
            Some(ActionData::Value(text)),
        ) => Some(Action::Team(TeamAction::SetText(*field, text.to_string()))),
        (
            Some(Action::AgentRequest(RequestAction::ReasonField)),
            AccessAction::SetValue,
            Some(ActionData::Value(text)),
        ) => Some(Action::AgentRequest(RequestAction::SetReason(
            text.to_string(),
        ))),
        (
            Some(Action::Worktree(WorktreeAction::Toggle)),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => (state.agent_board.worktrees_open == (desired == AccessAction::Collapse))
            .then_some(Action::Worktree(WorktreeAction::Toggle)),
        (
            Some(action @ Action::Team(TeamAction::Picker(which))),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => state
            .agent_board
            .team_draft
            .as_ref()
            .is_some_and(|draft| {
                (draft.picker == Some(*which)) == (desired == AccessAction::Collapse)
            })
            .then(|| action.clone()),
        (
            Some(Action::ConversationAgentPicker),
            desired @ (AccessAction::Expand | AccessAction::Collapse),
            _,
        ) => (state.agent_board.agent_picker_open == (desired == AccessAction::Collapse))
            .then_some(Action::ConversationAgentPicker),
        (action, AccessAction::Click | AccessAction::Focus, _) => action.clone(),
        _ => None,
    }
}

/// The open popover's title: its first section heading.
fn popover_title(board: &BoardLayout) -> Option<&str> {
    let popover = board.popover?;
    board
        .items
        .iter()
        .find(|item| {
            item.appearance == Appearance::Section
                && popover.contains(item.rect.x + 0.5, item.rect.y + 0.5)
        })
        .map(|item| item.label.as_str())
}
