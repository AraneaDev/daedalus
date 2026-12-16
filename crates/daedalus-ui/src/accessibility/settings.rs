use super::{bounds, editable_field, editable_multiline_field, named};
use accesskit::{
    Action, ActionData, ActionRequest, Invalid, Live, Node, NodeId, Orientation, Role, Toggled,
    TreeId,
};
use daedalus_ui::layout::Rect;
use daedalus_ui::layout::footer::WidgetFooterPreview;
use daedalus_ui::settings::{
    Control, ElementCardControl, SettingsAction, SettingsDialog, SettingsLayout,
};
use daedalus_ui::state::{ActiveOverlay, AppState};

const FIRST_CONTROL: u32 = 16;
const PANE_WIDGET_GROUP_START: u32 = 4;
const APPEARANCE_GROUP_START: u32 = 7;
const APPEARANCE_PREVIEW: u32 = 11;
const SCROLLBAR: u32 = 12;
const ELEMENT_CARD_START: u32 = 1 << 31;

fn revision_id(revision: u64, offset: u32) -> NodeId {
    // The high nibble identifies Settings, followed by the revision and the local node ID.
    NodeId((1 << 62) | ((revision & 0x0fff_ffff) << 32) | u64::from(offset))
}

fn id(dialog: &SettingsDialog, offset: u32) -> NodeId {
    revision_id(dialog.revision(), offset)
}

fn scrollbar_id(dialog: &SettingsDialog) -> NodeId {
    revision_id(dialog.scrollbar_revision(), SCROLLBAR)
}

fn control_offset(index: usize) -> u32 {
    // A control and its editable text child have their own consecutive slots.
    u32::try_from(index * 2 + FIRST_CONTROL as usize).expect("settings control ID")
}

#[cfg(test)]
fn control_id(settings: &SettingsDialog, control: Control) -> NodeId {
    let index = settings
        .control_order()
        .position(|candidate| candidate == control)
        .expect("settings control in order");
    id(settings, control_offset(index))
}

const NAVIGATION: u32 = 0;
const HEADING: u32 = 1;
const GUIDANCE: u32 = 2;
const FEEDBACK: u32 = 3;

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

fn status_node(message: impl Into<String>, failed: bool) -> Node {
    let mut status = named(if failed { Role::Alert } else { Role::Status }, message);
    status.set_live(if failed {
        Live::Assertive
    } else {
        Live::Polite
    });
    status
}

fn status_node_at(message: impl Into<String>, failed: bool, rect: Rect) -> Node {
    let mut status = status_node(message, failed);
    status.set_bounds(bounds(rect));
    status
}

fn append_child(dialog: &mut Node, nodes: &mut Vec<(NodeId, Node)>, node_id: NodeId, node: Node) {
    dialog.push_child(node_id);
    nodes.push((node_id, node));
}

fn guidance_node(settings: &SettingsDialog, layout: &SettingsLayout) -> Option<Node> {
    if let Some(report) = settings.widget_report() {
        let mut status = named(Role::Status, report.status_text());
        status.set_description(settings.widget_report_freshness());
        status.set_live(Live::Polite);
        status.set_bounds(bounds(layout.guidance));
        return Some(status);
    }
    let guidance = settings.assignment_launch_summary().map_or_else(
        || settings.guidance().join(" "),
        |summary| format!("Launch targets. {summary}"),
    );
    if guidance.trim().is_empty() {
        return None;
    }
    let mut guidance = named(Role::Label, guidance);
    guidance.set_bounds(bounds(layout.guidance));
    Some(guidance)
}

/// The exit prompt, error, or status line shown under the settings content, in priority order.
fn feedback_node(state: &AppState, layout: &SettingsLayout) -> Option<Node> {
    let settings = &state.settings;
    if let Some(prompt) = settings.widget_exit_prompt() {
        return Some(status_node_at(prompt, false, layout.hint));
    }
    if let Some(error) = settings
        .error
        .as_deref()
        .or_else(|| settings.widget_recovery_hint())
    {
        return Some(status_node(error, true));
    }
    if let Some((message, failed)) = settings
        .status_feedback()
        .or_else(|| settings.preset_launch_feedback())
        .or_else(|| settings.widget_report_refresh_feedback())
        .or_else(|| {
            settings
                .widget_save_feedback()
                .map(|feedback| (feedback, false))
        })
        .or_else(|| {
            settings
                .workspace_settings_feedback()
                .map(|message| (message, false))
        })
    {
        return Some(status_node_at(message, failed, layout.hint));
    }
    if settings.runner_output_source().is_some()
        && let Err(message) = state.runner_report_recipient()
    {
        return Some(status_node_at(message, false, layout.hint));
    }
    None
}

/// Appends the heading, guidance, and feedback nodes, and returns the section navigation node,
/// which collects the navigation controls and is pushed after them.
fn append_settings_header(
    state: &AppState,
    layout: &SettingsLayout,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Node {
    let settings = &state.settings;
    let mut navigation = named(
        Role::Navigation,
        if settings.widget_editor_page().is_some() {
            "Widget editor sections"
        } else {
            "Settings sections"
        },
    );
    navigation.set_bounds(bounds(layout.navigation));
    if !settings.is_standalone_output() {
        dialog.push_child(id(settings, NAVIGATION));
    }
    let heading = settings.heading();
    if !heading.is_empty() {
        let mut heading = named(Role::Heading, heading);
        if settings.is_assignments_page() {
            heading.set_description(settings.position_label());
        }
        heading.set_bounds(bounds(layout.section));
        append_child(dialog, nodes, id(settings, HEADING), heading);
    }
    if let Some(guidance) = guidance_node(settings, layout) {
        append_child(dialog, nodes, id(settings, GUIDANCE), guidance);
    }
    if let Some(feedback) = feedback_node(state, layout) {
        append_child(dialog, nodes, id(settings, FEEDBACK), feedback);
    }
    navigation
}

fn appearance_preview_node(settings: &SettingsDialog, layout: &SettingsLayout) -> Option<Node> {
    let preview = layout.preview?;
    let name = settings.appearance_preview_name()?;
    let mut sample = named(Role::Group, "Appearance preview");
    sample.set_description(format!("{name}: Ready"));
    sample.set_bounds(bounds(preview));
    Some(sample)
}

fn settings_scrollbar_node(layout: &SettingsLayout, track: Rect) -> Node {
    let mut scrollbar = named(Role::ScrollBar, "Settings content");
    let value = layout.scroll_fraction_after_pages(0);
    let step = (layout.scroll_fraction_after_pages(1) - value)
        .max(value - layout.scroll_fraction_after_pages(-1));
    scrollbar.set_bounds(bounds(track));
    scrollbar.set_orientation(Orientation::Vertical);
    scrollbar.set_min_numeric_value(0.);
    scrollbar.set_max_numeric_value(100.);
    scrollbar.set_numeric_value(100. * f64::from(value));
    scrollbar.set_numeric_value_step(100. * f64::from(step));
    for action in [
        Action::SetValue,
        Action::Increment,
        Action::Decrement,
        Action::ScrollUp,
        Action::ScrollDown,
    ] {
        scrollbar.add_action(action);
    }
    scrollbar
}

fn settings_group_nodes(settings: &SettingsDialog, layout: &SettingsLayout) -> Vec<(NodeId, Node)> {
    let mut groups: Vec<_> = layout
        .pane_widget_groups
        .iter()
        .map(|section| {
            let group = section.group;
            let mut node = named(Role::Group, group.label());
            node.set_bounds(bounds(section.bounds));
            (id(settings, PANE_WIDGET_GROUP_START + group as u32), node)
        })
        .collect();
    groups.extend(layout.widget_appearance_groups.iter().map(|section| {
        let mut node = named(Role::Group, section.group.label());
        node.set_bounds(bounds(section.bounds));
        (
            id(settings, APPEARANCE_GROUP_START + section.group as u32),
            node,
        )
    }));
    groups.extend(layout.element_cards.iter().map(|&(index, card)| {
        let mut node = named(Role::Group, format!("Element {}", index + 1));
        node.set_bounds(bounds(card));
        (id(settings, ELEMENT_CARD_START + index as u32), node)
    }));
    groups
}

/// The read-only widget preview that stands in for the first custom detail control.
fn live_preview_group(
    preview: &WidgetFooterPreview,
    next_run_id: &mut u64,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Node {
    let mut group = named(Role::Group, "Widget preview");
    group.set_bounds(bounds(preview.bounds));
    for cell in preview
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .chain(&preview.standalone)
    {
        let mut node = super::widget_footer::widget_cell_node(cell.bounds, &cell.text, cell.kind);
        if node.role() == Role::Button {
            node.clear_actions();
            node.set_disabled();
        }
        let child = NodeId(*next_run_id);
        *next_run_id += 1;
        group.push_child(child);
        nodes.push((child, node));
    }
    group
}

fn is_heading_control(settings: &SettingsDialog, control: Control) -> bool {
    settings.is_output_heading(control)
        || matches!(control, Control::DiagnosticHeading(_))
        || matches!(
            control,
            Control::ElementCard(_, ElementCardControl::Heading)
        )
        || control.status_heading().is_some()
        || control.settings_scope_heading().is_some()
        || matches!(
            control,
            Control::CustomSourceHeading | Control::CustomObservedHeading
        )
}

fn field_node(
    settings: &SettingsDialog,
    control: Control,
    offset: u32,
    enabled: bool,
    next_run_id: &mut u64,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Node {
    let label = control.field_label().unwrap();
    let mut field = if control.is_multiline_field() {
        if enabled {
            editable_multiline_field(
                &label,
                settings.value(control).unwrap_or_default(),
                settings.selection(control),
                next_run_id,
                nodes,
            )
        } else {
            named(Role::MultilineTextInput, label)
        }
    } else if enabled {
        editable_field(
            &label,
            settings.value(control).unwrap_or_default(),
            id(settings, offset + 1),
            settings.selection(control),
            nodes,
        )
    } else {
        let mut field = named(Role::TextInput, label);
        if let Some(value) = settings.value(control) {
            field.set_value(value);
        }
        field
    };
    if let Some(placeholder) = control.field_placeholder() {
        field.set_placeholder(placeholder);
    }
    if settings.widget_exit_prompt().is_none()
        && settings.error.is_some()
        && settings.invalid_field == Some(control)
    {
        field.set_invalid(Invalid::True);
        field.set_error_message(id(settings, FEEDBACK));
    }
    field
}

fn picker_node(state: &AppState, control: Control, enabled: bool) -> Node {
    let settings = &state.settings;
    let (label, value) = if control == Control::CustomTemplate {
        (
            "Template",
            settings.widget_template_picker_text().to_owned(),
        )
    } else {
        ("Send to agent", state.runner_report_recipient_name())
    };
    let mut select = named(Role::ComboBox, label);
    select.set_value(value);
    select.set_expanded(settings.picker_expanded(control).unwrap_or(false));
    if enabled {
        select.add_action(Action::Click);
    }
    select
}

fn button_label(settings: &SettingsDialog, control: Control) -> String {
    if let Some(agent) = control.add_agent_name() {
        return format!("Add {agent}");
    }
    match control {
        Control::Prev => "Previous assignment".into(),
        Control::Next => "Next assignment".into(),
        Control::TogglePresetList => format!("{} presets", settings.label(control)),
        Control::Add => "Add command".into(),
        Control::GoToWidgetElement => "Go to selected element".into(),
        _ => settings.label(control),
    }
}

fn button_node(state: &AppState, control: Control, enabled: bool) -> Node {
    let settings = &state.settings;
    let mut button = named(Role::Button, button_label(settings, control));
    if control == Control::Launch {
        button.set_described_by(vec![id(settings, GUIDANCE)]);
    } else if control == Control::CustomKeepEditing {
        button.set_described_by(vec![id(settings, FEEDBACK)]);
    } else if control == Control::ForwardOutput {
        button.set_description(format!(
            "{} Recipient: {}.",
            daedalus_ui::state::FAILURE_FORWARD_SCOPE,
            state.runner_report_recipient_name()
        ));
    }
    if let Some(expanded) = settings.picker_expanded(control) {
        button.set_expanded(expanded);
    }
    if let Some(selected) = settings.picker_option_selected(control) {
        button.set_toggled(toggled(selected));
    }
    if (control.is_settings_navigation() && control != Control::AgentDispatch)
        || matches!(
            control,
            Control::SelectAssignment(_)
                | Control::CustomCommandSource
                | Control::CustomPublishedSource
                | Control::SelectWidget(_)
                | Control::SelectTemplate(_)
        )
    {
        button.set_toggled(toggled(settings.page_selected(control)));
    }
    if enabled {
        button.add_action(Action::Click);
    }
    button
}

fn clickable(mut node: Node, enabled: bool) -> Node {
    if enabled {
        node.add_action(Action::Click);
    }
    node
}

/// Builds the node for one visible settings control, including its focus, disabled state, and bounds.
fn control_node(
    state: &AppState,
    (control, rect): (Control, Rect),
    offset: u32,
    next_run_id: &mut u64,
    nodes: &mut Vec<(NodeId, Node)>,
) -> Node {
    let settings = &state.settings;
    let focusable = settings.enabled(control);
    let enabled = focusable && !state.settings_widget_action_pending(control);
    let read_only = settings.is_read_only_text(control);
    let mut node = match settings.checkbox_checked(control) {
        _ if is_heading_control(settings, control) => named(Role::Heading, settings.label(control)),
        _ if settings.is_import_review_text(control) => named(Role::Label, settings.label(control)),
        _ if matches!(
            control,
            Control::StatusNoAgents | Control::CustomElementPosition
        ) =>
        {
            status_node(settings.label(control), false)
        }
        _ if read_only => {
            let mut text = Node::new(Role::Label);
            text.set_value(settings.label(control));
            text
        }
        _ if control.widget_appearance_group().is_some() => {
            let mut radio = named(Role::RadioButton, settings.label(control));
            radio.set_toggled(toggled(settings.page_selected(control)));
            clickable(radio, enabled)
        }
        Some(checked) => {
            let mut checkbox = named(Role::CheckBox, settings.label(control));
            checkbox.set_toggled(toggled(checked));
            clickable(checkbox, enabled)
        }
        None if control.field_label().is_some() => {
            field_node(settings, control, offset, enabled, next_run_id, nodes)
        }
        None if matches!(control, Control::RunnerRecipient | Control::CustomTemplate) => {
            picker_node(state, control, enabled)
        }
        _ => button_node(state, control, enabled),
    };
    if focusable {
        node.add_action(Action::Focus);
    }
    if !enabled && !read_only {
        node.set_disabled();
    }
    node.set_bounds(bounds(rect));
    node
}

fn group_offset(control: Control) -> Option<u32> {
    control
        .pane_widget_group()
        .map(|group| PANE_WIDGET_GROUP_START + group as u32)
        .or_else(|| {
            control
                .widget_appearance_group()
                .map(|group| APPEARANCE_GROUP_START + group as u32)
        })
        .or_else(|| {
            control
                .element_card_index()
                .map(|index| ELEMENT_CARD_START + index as u32)
        })
}

/// Hangs a control under the navigation, its visible group, or the dialog itself. A group joins
/// the dialog when its first control does, so groups keep the order of their controls.
fn attach_to_group(
    settings: &SettingsDialog,
    control: Control,
    node_id: NodeId,
    dialog: &mut Node,
    navigation: &mut Node,
    groups: &mut [(NodeId, Node)],
) {
    if control.is_settings_navigation() {
        navigation.push_child(node_id);
    } else if let Some(offset) = group_offset(control)
        && let Some((group_id, parent)) = groups
            .iter_mut()
            .find(|(group_id, _)| *group_id == id(settings, offset))
    {
        if parent.children().is_empty() {
            dialog.push_child(*group_id);
        }
        parent.push_child(node_id);
    } else {
        dialog.push_child(node_id);
    }
}

pub(super) fn fields(
    state: &AppState,
    dialog: &mut Node,
    nodes: &mut Vec<(NodeId, Node)>,
    modal: Rect,
    scale: f32,
) -> NodeId {
    let settings = &state.settings;
    dialog.set_bounds(bounds(modal));
    let layout = settings.layout(modal, scale);
    let mut navigation = append_settings_header(state, &layout, dialog, nodes);
    if let Some(sample) = appearance_preview_node(settings, &layout) {
        append_child(dialog, nodes, id(settings, APPEARANCE_PREVIEW), sample);
    }
    if let Some((track, _)) = layout.scrollbar {
        let scrollbar = settings_scrollbar_node(&layout, track);
        append_child(dialog, nodes, scrollbar_id(settings), scrollbar);
    }
    let mut groups = settings_group_nodes(settings, &layout);
    let control_order: Vec<_> = settings.control_order().collect();
    let node_offset = |control| {
        let index = control_order
            .iter()
            .position(|&candidate| candidate == control)
            .expect("visible settings control in order");
        control_offset(index)
    };
    // Multiline arguments use their own run IDs to leave the settings control offsets intact.
    let mut next_argument_run_id = 1u64 << 63;
    for &(control, rect) in &layout.controls {
        let offset = node_offset(control);
        let node_id = id(settings, offset);
        if control == Control::CustomDetail(0)
            && let Some(preview) = &layout.live_widget_preview
        {
            let group = live_preview_group(preview, &mut next_argument_run_id, nodes);
            append_child(dialog, nodes, node_id, group);
            continue;
        }
        let node = control_node(
            state,
            (control, rect),
            offset,
            &mut next_argument_run_id,
            nodes,
        );
        attach_to_group(
            settings,
            control,
            node_id,
            dialog,
            &mut navigation,
            &mut groups,
        );
        nodes.push((node_id, node));
    }
    nodes.extend(groups);
    if !settings.is_standalone_output() {
        nodes.push((id(settings, NAVIGATION), navigation));
    }
    let controls = &layout.controls;
    if controls
        .iter()
        .any(|(control, _)| *control == settings.focus)
    {
        id(settings, node_offset(settings.focus))
    } else {
        controls.first().map_or(NodeId(0), |(control, _)| {
            id(settings, node_offset(*control))
        })
    }
}

pub(crate) fn settings_scroll_action(
    state: &mut AppState,
    request: &ActionRequest,
    (width, height, scale): (f32, f32, f32),
) -> bool {
    if request.target_tree != TreeId::ROOT
        || state.active_overlay() != Some(ActiveOverlay::Settings)
        || request.target_node != scrollbar_id(&state.settings)
    {
        return false;
    }
    let settings = &mut state.settings;
    let layout = settings.layout(settings.modal_rect(width, height, scale), scale);
    if layout.scrollbar.is_none() {
        return false;
    }
    let fraction = match (request.action, &request.data) {
        (Action::SetValue, Some(ActionData::NumericValue(percent))) if percent.is_finite() => {
            (*percent / 100.).clamp(0., 1.) as f32
        }
        (Action::Increment | Action::ScrollDown, _) => layout.scroll_fraction_after_pages(1),
        (Action::Decrement | Action::ScrollUp, _) => layout.scroll_fraction_after_pages(-1),
        _ => return false,
    };
    settings.scroll_to_fraction(fraction, &layout, scale);
    true
}

pub(crate) fn settings_action(
    state: &mut AppState,
    request: &ActionRequest,
) -> Option<SettingsAction> {
    if request.target_tree != TreeId::ROOT
        || state.active_overlay() != Some(ActiveOverlay::Settings)
    {
        return None;
    }
    let settings = &state.settings;
    let index = (request.target_node.0 as u32).checked_sub(FIRST_CONTROL)? / 2;
    let index = index as usize;
    if id(settings, control_offset(index)) != request.target_node {
        return None;
    }
    let control = settings
        .control_order()
        .nth(index)
        .filter(|&control| settings.enabled(control))?;
    if request.action == Action::Click && state.settings_widget_action_pending(control) {
        return None;
    }
    let settings = &mut state.settings;
    match request.action {
        Action::Focus => settings.set_focus(control),
        Action::Click if control.field_label().is_none() => {
            return Some(settings.activate(control));
        }
        Action::SetValue if control.field_label().is_some() => {
            let Some(ActionData::Value(value)) = &request.data else {
                return None;
            };
            settings.set_value(control, value);
        }
        _ => return None,
    }
    Some(SettingsAction::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::actions::DefaultAgent;

    fn request(
        settings: &SettingsDialog,
        control: Control,
        action: Action,
        data: Option<ActionData>,
    ) -> ActionRequest {
        ActionRequest {
            target_node: control_id(settings, control),
            target_tree: TreeId::ROOT,
            action,
            data,
        }
    }

    fn click(state: &mut AppState, control: Control) -> Option<SettingsAction> {
        let req = request(&state.settings, control, Action::Click, None);
        settings_action(state, &req)
    }

    #[test]
    fn launch_button_announces_its_visible_label_and_guidance() {
        let mut state = AppState::new();
        state.settings.begin(Vec::new());
        let target = control_id(&state.settings, Control::Launch);
        let tree = crate::accessibility::tree(&state, 1200., 900., 1.);
        let (_, button) = tree.nodes.iter().find(|(id, _)| *id == target).unwrap();
        assert_eq!(button.label(), Some("Save & launch"));
        assert!(!button.described_by().is_empty());
    }

    #[test]
    fn long_widget_reports_expose_unique_accessibility_nodes() {
        use daedalus_proto::workbench::{
            WidgetInstance, WidgetResult, WorkbenchState, WorkspaceDocument,
        };
        use std::collections::HashSet;

        let mut state = AppState::new();
        let settings = &mut state.settings;
        settings.begin(Vec::new());
        settings.custom_supported = true;
        settings.open_custom_page();
        let mut document = WorkspaceDocument::new("Build".into());
        document.widgets.push(WidgetInstance {
            id: "checks".into(),
            name: "Checks".into(),
            pinned: true,
            template: None,
            definition: Some(Default::default()),
        });
        settings.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
        assert!(settings.open_widget_report(0));
        settings.update_widget_detail_result(WidgetResult {
            label: "Ready".into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: (0..150)
                .map(|index| (format!("Reading {index}"), "Value".into()))
                .collect(),
            observed_keys: Default::default(),
            element_values: Default::default(),
        });
        let Some(Control::CustomDetail(index)) = settings.control_order().nth(124) else {
            panic!("expected report reading");
        };
        let report_control = control_id(settings, Control::CustomDetail(index));
        let (width, height, dpi) = (600., 480., 1.);
        let tree = crate::accessibility::tree(&state, width, height, dpi);
        let (scrollbar, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ScrollBar)
            .expect("long reports need an accessible scrollbar");
        assert!(node.supports_action(Action::SetValue));
        assert!(node.supports_action(Action::ScrollDown));
        assert_eq!(node.numeric_value(), Some(0.));
        let report_layout = state
            .settings
            .layout(state.settings.modal_rect(width, height, dpi), dpi);
        assert_eq!(
            node.bounds(),
            report_layout.scrollbar.map(|(track, _)| bounds(track))
        );
        let scroll = |state: &mut AppState, action, data| {
            settings_scroll_action(
                state,
                &ActionRequest {
                    target_node: *scrollbar,
                    target_tree: TreeId::ROOT,
                    action,
                    data,
                },
                (width, height, dpi),
            )
        };
        assert!(scroll(&mut state, Action::ScrollDown, None));
        let scrolled = crate::accessibility::tree(&state, width, height, dpi);
        let value = scrolled
            .nodes
            .iter()
            .find(|(id, _)| id == scrollbar)
            .and_then(|(_, node)| node.numeric_value());
        assert!(value.is_some_and(|value| value > 0. && value < 100.));
        assert!(!scroll(
            &mut state,
            Action::SetValue,
            Some(ActionData::NumericValue(f64::NAN))
        ));
        assert!(scroll(
            &mut state,
            Action::SetValue,
            Some(ActionData::NumericValue(100.))
        ));
        let end = crate::accessibility::tree(&state, width, height, dpi);
        assert!(
            end.nodes
                .iter()
                .any(|(id, node)| id == scrollbar && node.numeric_value() == Some(100.))
        );
        assert!(end.nodes.iter().any(|(_, node)| {
            node.value()
                .is_some_and(|value| value.contains("Reading 149"))
        }));
        assert!(scroll(&mut state, Action::ScrollUp, None));
        assert!(scroll(
            &mut state,
            Action::SetValue,
            Some(ActionData::NumericValue(0.))
        ));
        state
            .settings
            .scroll_at(-(index as isize), width, height, dpi);
        let target = control_id(&state.settings, Control::CustomDetail(index));
        assert_ne!(target, report_control);
        let tree = crate::accessibility::tree(&state, width, height, dpi);
        assert!(tree.nodes.iter().any(|(id, node)| {
            *id == target && node.value().is_some_and(|value| value.contains("Reading"))
        }));
        let mut ids = HashSet::new();
        for (id, _) in &tree.nodes {
            assert!(ids.insert(*id), "duplicated accessibility node {id:?}");
        }
        assert!(state.settings.open_widget_report(0));
        assert!(!scroll(&mut state, Action::ScrollDown, None));
    }

    #[test]
    fn pane_widget_groups_expose_matching_controls_and_picker_options() {
        use daedalus_proto::PaneRole;
        use daedalus_ui::settings::PaneWidgetPreset;

        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.cargo_shortcuts_available = true;
        click(&mut state, Control::WidgetsPage);
        click(&mut state, Control::ServicePreset);
        let tree = crate::accessibility::tree(&state, 1200., 900., 1.);
        let group = |name| {
            &tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Group && node.label() == Some(name))
                .unwrap()
                .1
        };
        let contains = |group_name, control| {
            group(group_name)
                .children()
                .contains(&control_id(&state.settings, control))
        };
        assert!(contains("Cargo shortcuts", Control::CargoTestShortcut));
        assert!(contains("Service", Control::ServicePreset));
        assert!(contains(
            "Service",
            Control::ChoosePaneWidgetPreset(PaneRole::Service, PaneWidgetPreset::Command)
        ));
        assert!(!contains("Service", Control::RunnerPreset));
        assert!(contains("Runner", Control::RunnerPreset));
    }

    #[test]
    fn runner_detail_picker_announces_expansion_and_the_current_choice() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::WidgetsPage);
        state.settings.widgets.runner.show_warnings = Some(false);
        click(&mut state, Control::RunnerWarnings);
        let option = Control::ChooseRunnerWarnings(Some(false));
        state.settings.set_focus(option);
        let tree = crate::accessibility::tree(&state, 440., 620., 1.);
        let node = |control| {
            let id = control_id(&state.settings, control);
            &tree
                .nodes
                .iter()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
        };
        let trigger = node(Control::RunnerWarnings);
        let selected = node(option);
        let group = &tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Group && node.label() == Some("Runner"))
            .unwrap()
            .1;
        assert_eq!(trigger.is_expanded(), Some(true));
        assert_eq!(selected.label(), Some("Hide"));
        assert_eq!(selected.toggled(), Some(Toggled::True));
        assert!(
            group
                .children()
                .contains(&control_id(&state.settings, option))
        );
        assert_eq!(tree.focus, control_id(&state.settings, option));
        assert!(selected.bounds().unwrap().y1 <= node(Control::Save).bounds().unwrap().y0);
    }

    #[test]
    fn arguments_expose_preserved_multiline_text_runs_to_accessibility() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Claude));
        click(&mut state, Control::AddArgument);
        set(&mut state, Control::Argument(0), "one\r\n二\n");
        let tree = crate::accessibility::tree(&state, 1200., 900., 1.);
        let field_id = control_id(&state.settings, Control::Argument(0));
        let field = &tree.nodes.iter().find(|(id, _)| *id == field_id).unwrap().1;
        assert_eq!(field.role(), Role::MultilineTextInput);
        assert!(!field.is_required());
        let runs: Vec<_> = field
            .children()
            .iter()
            .map(|id| {
                &tree
                    .nodes
                    .iter()
                    .find(|(candidate, _)| candidate == id)
                    .unwrap()
                    .1
            })
            .collect();
        assert_eq!(
            runs.iter()
                .map(|node| node.value().unwrap())
                .collect::<Vec<_>>(),
            ["one\r\n", "二\n", ""]
        );
        assert_eq!(
            field.text_selection().unwrap().focus.node,
            field.children()[2]
        );
        assert_eq!(field.text_selection().unwrap().focus.character_index, 0);
        let Some(SettingsAction::Save(entries)) = click(&mut state, Control::Save) else {
            panic!("expected Save");
        };
        assert_eq!(entries[0].argv, ["claude", "one\r\n二\n"]);
    }

    #[test]
    fn advanced_widget_definition_exposes_real_accessible_lines() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.custom_supported = true;
        state.settings.widget_workspace = Some(daedalus_proto::WorkspaceId::new());
        state.settings.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        state.settings.open_custom_page();
        click(&mut state, Control::CustomNew);
        click(&mut state, Control::CustomAdvanced);
        click(&mut state, Control::CustomOpenDefinition);
        set(
            &mut state,
            Control::CustomDefinition,
            "{\r\n  \"rules\": []\n}\n",
        );
        let tree = crate::accessibility::tree(&state, 1200., 900., 1.);
        let node = |id| {
            &tree
                .nodes
                .iter()
                .find(|(candidate, _)| id == *candidate)
                .unwrap()
                .1
        };
        let field = node(control_id(&state.settings, Control::CustomDefinition));
        assert_eq!(field.role(), Role::MultilineTextInput);
        assert_eq!(
            field
                .children()
                .iter()
                .map(|id| node(*id).value().unwrap())
                .collect::<Vec<_>>(),
            ["{\r\n", "  \"rules\": []\n", "}\n", ""]
        );
        assert_eq!(
            field.text_selection().unwrap().focus.node,
            field.children()[3]
        );
    }

    #[test]
    fn reset_controls_backup_rejects_queued_accessibility_clicks() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        std::fs::write(&path, "[personalization.keys]\nleft='h'\ndown='j'\nup='k'\nright='l'\nzoom='z'\nsidebar='b'\nactions='a'\nsessions='u'\n").unwrap();
        let prefs =
            daedalus_ui::view_preferences::ViewPreferences::new(&path, &root.path().join("socket"));
        let mut state = AppState::new();
        state.settings.begin_local_preferences();
        let reset = request(&state.settings, Control::ResetControls, Action::Click, None);
        assert!(matches!(
            settings_action(&mut state, &reset),
            Some(SettingsAction::ResetControls)
        ));
        state
            .settings
            .review_controls(prefs.preview_controls(false).unwrap());
        assert!(settings_action(&mut state, &reset).is_none());
        let confirm = request(
            &state.settings,
            Control::ConfirmControls,
            Action::Click,
            None,
        );
        click(&mut state, Control::CancelControls);
        assert!(settings_action(&mut state, &confirm).is_none());
    }

    #[test]
    fn executable_preset_exposes_current_choice_and_rejects_stale_accessibility_actions() {
        use daedalus_ui::settings::PresetExecutable;
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Claude));
        click(&mut state, Control::ExecutablePreset);
        let tree = crate::accessibility::tree(&state, 1200., 900., 1.);
        let node = |control| {
            let id = control_id(&state.settings, control);
            &tree
                .nodes
                .iter()
                .find(|(candidate, _)| *candidate == id)
                .unwrap()
                .1
        };
        assert_eq!(node(Control::ExecutablePreset).is_expanded(), Some(true));
        assert_eq!(
            node(Control::ChooseExecutablePreset(PresetExecutable::Agent(
                daedalus_proto::actions::DefaultAgent::Claude
            )))
            .toggled(),
            Some(Toggled::True)
        );
        let stale = request(
            &state.settings,
            Control::ChooseExecutablePreset(PresetExecutable::Cargo),
            Action::Click,
            None,
        );
        click(&mut state, Control::ExecutablePreset);
        assert!(settings_action(&mut state, &stale).is_none());
        assert_eq!(state.settings.value(Control::Executable), Some("claude"));
    }

    #[test]
    fn successful_preset_launch_announces_confirmation_and_focuses_the_preset() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Claude));
        let workspace = daedalus_proto::WorkspaceId::new();
        let launch = state.settings.start_preset_launch(workspace);
        assert!(
            state
                .settings
                .finish_preset_launch(workspace, launch, Ok(Vec::new()))
        );
        let tree = crate::accessibility::tree(&state, 1024., 760., 1.);
        assert!(tree.nodes.iter().any(|(_, node)| {
            node.role() == Role::Status
                && node.label() == Some("Shared settings saved and selected terminals started.")
                && node.live() == Some(Live::Polite)
        }));
        assert_eq!(
            tree.focus,
            control_id(&state.settings, Control::SelectAssignment(0))
        );
    }

    #[test]
    fn templates_navigation_exposes_its_selected_state() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.custom_supported = true;
        for selected in [Control::WorkspacePage, Control::TemplatesPage] {
            click(&mut state, selected);
            let tree = crate::accessibility::tree(&state, 1024., 760., 1.);
            for control in [Control::WorkspacePage, Control::TemplatesPage] {
                let id = control_id(&state.settings, control);
                let (_, node) = tree
                    .nodes
                    .iter()
                    .find(|(node_id, _)| *node_id == id)
                    .unwrap();
                assert_eq!(
                    node.toggled(),
                    Some(if control == selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                );
            }
        }
    }

    #[test]
    fn pane_widget_settings_expose_close_and_stable_cargo_checkboxes() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.cargo_shortcuts_available = true;
        click(&mut state, Control::WidgetsPage);
        for checked in [true, false] {
            let tree = crate::accessibility::tree(&state, 1024., 760., 1.);
            let close = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some("Close"))
                .unwrap();
            let (_, toggle) = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::CheckBox && node.label() == Some("Show Cargo Test")
                })
                .unwrap();
            assert!(close.1.bounds().unwrap().y0 < toggle.bounds().unwrap().y0);
            assert_eq!(
                toggle.toggled(),
                Some(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
            );
            assert!(click(&mut state, Control::CargoTestShortcut).is_some());
            let close = ActionRequest {
                target_node: close.0,
                target_tree: TreeId::ROOT,
                action: Action::Click,
                data: None,
            };
            assert!(matches!(
                settings_action(&mut state, &close),
                Some(SettingsAction::Cancel)
            ));
        }
    }

    fn set(state: &mut AppState, control: Control, value: &str) {
        let req = request(
            &state.settings,
            control,
            Action::SetValue,
            Some(ActionData::Value(value.into())),
        );
        assert!(matches!(
            settings_action(state, &req),
            Some(SettingsAction::None)
        ));
    }

    #[test]
    fn widget_editor_navigation_exposes_current_section_and_retires_stale_controls() {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.custom_supported = true;
        state.settings.widget_workspace = Some(daedalus_proto::WorkspaceId::new());
        state.settings.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Project".into()),
            repo_baseline: None,
        });
        click(&mut state, Control::CustomWidgetsPage);
        click(&mut state, Control::CustomNew);
        let tree = crate::accessibility::tree(&state, 320., 460., 1.);
        let (_, navigation) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Navigation)
            .unwrap();
        assert_eq!(navigation.label(), Some("Widget editor sections"));
        let nodes = navigation
            .children()
            .iter()
            .map(|child| &tree.nodes.iter().find(|(id, _)| id == child).unwrap().1)
            .collect::<Vec<_>>();
        assert_eq!(
            nodes
                .iter()
                .map(|node| node.label().unwrap())
                .collect::<Vec<_>>(),
            ["Definition", "Appearance", "Elements", "Advanced"]
        );
        assert_eq!(nodes[0].toggled(), Some(Toggled::True));
        assert_eq!(tree.focus, control_id(&state.settings, Control::CustomName));
        let old = request(
            &state.settings,
            Control::CustomElements,
            Action::Click,
            None,
        );
        assert!(click(&mut state, Control::CustomAppearance).is_some());
        assert_eq!(
            state.settings.widget_editor_page(),
            Some(Control::CustomAppearance)
        );
        assert!(settings_action(&mut state, &old).is_none());
        let tree = crate::accessibility::tree(&state, 1024., 760., 1.);
        let find = |name| {
            &tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Group && node.label() == Some(name))
                .unwrap()
                .1
        };
        assert_eq!(
            find("Appearance preview").description(),
            Some("Widget: Ready")
        );
        for (group, selected) in [
            ("Style", "Badge"),
            ("Density", "Standard"),
            ("Surface", "Automatic"),
            ("Status display", "Light + text"),
        ] {
            let children = find(group).children();
            assert_eq!(children.len(), 3);
            for child in children {
                let radio = &tree.nodes.iter().find(|(id, _)| id == child).unwrap().1;
                assert_eq!(radio.role(), Role::RadioButton);
                assert_eq!(
                    radio.toggled(),
                    Some(if radio.label() == Some(selected) {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                );
            }
        }
    }

    #[test]
    fn assignment_controls_follow_visible_bounds_enabled_state_and_focus() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        for (w, h, scale) in [(320., 480., 1.), (2400., 1600., 2.)] {
            let update = crate::accessibility::tree(&state, w, h, scale);
            assert_eq!(update.focus, control_id(&state.settings, Control::Add));
            let (_, navigation) = update
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Navigation)
                .unwrap();
            assert!(
                navigation
                    .children()
                    .contains(&control_id(&state.settings, Control::AssignmentsPage))
            );
            let (_, heading) = update
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Heading)
                .unwrap();
            assert_eq!(heading.label(), Some("Launch presets"));
            for (control, r) in state
                .settings
                .layout(state.settings.modal_rect(w, h, scale), scale)
                .controls
            {
                let node_id = control_id(&state.settings, control);
                let n = &update.nodes.iter().find(|(i, _)| *i == node_id).unwrap().1;
                assert_eq!(n.bounds(), Some(bounds(r)));
                if control.settings_scope_heading().is_some() {
                    assert_eq!(n.role(), Role::Heading);
                } else {
                    assert_eq!(n.is_disabled(), !state.settings.enabled(control));
                }
                assert_eq!(
                    n.supports_action(Action::Focus),
                    state.settings.enabled(control)
                );
            }
        }
        assert!(click(&mut state, Control::Launch).is_none());
    }

    #[test]
    fn launch_preset_heading_describes_position_and_removal_focuses_the_remaining_preset() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        let check_heading = |state: &AppState, position, focus| {
            let tree = crate::accessibility::tree(state, 320., 480., 1.);
            let (_, heading) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Heading)
                .unwrap();
            assert_eq!(heading.label(), Some("Launch presets"));
            assert_eq!(heading.description(), Some(position));
            assert_eq!(tree.focus, control_id(&state.settings, focus));
        };
        check_heading(&state, "No assignments", Control::Add);
        click(&mut state, Control::AddAgent(DefaultAgent::Codex));
        check_heading(&state, "1 of 1", Control::Name);
        click(&mut state, Control::AddAgent(DefaultAgent::Claude));
        check_heading(&state, "2 of 2", Control::Name);
        click(&mut state, Control::SelectAssignment(0));
        click(&mut state, Control::Remove);
        check_heading(&state, "1 of 1", Control::SelectAssignment(0));
        click(&mut state, Control::Remove);
        check_heading(&state, "No assignments", Control::Add);
    }

    #[test]
    fn launch_preset_navigation_wraps_and_keeps_keyboard_focus() {
        use winit::keyboard::{Key, ModifiersState, NamedKey};

        let mut state = AppState::new();
        state.settings.begin(vec![]);
        for _ in 0..4 {
            click(&mut state, Control::AddAgent(DefaultAgent::Codex));
        }
        let tree = crate::accessibility::tree(&state, 320., 480., 1.);
        assert!(!tree.nodes.iter().any(|(_, node)| {
            matches!(
                node.label(),
                Some("Previous assignment" | "Next assignment")
            )
        }));
        click(&mut state, Control::AddAgent(DefaultAgent::Agy));
        for (control, label, position) in [
            (Control::Next, "Next assignment", "1 of 5"),
            (Control::Prev, "Previous assignment", "5 of 5"),
        ] {
            state.settings.set_focus(control);
            state
                .settings
                .key(&Key::Named(NamedKey::Enter), ModifiersState::empty());
            assert_eq!(state.settings.position_label(), position);
            let tree = crate::accessibility::tree(&state, 320., 480., 1.);
            assert_eq!(tree.focus, control_id(&state.settings, control));
            assert!(
                tree.nodes
                    .iter()
                    .any(|(id, node)| { *id == tree.focus && node.label() == Some(label) })
            );
        }
    }

    #[test]
    fn composed_widget_details_expose_values_as_static_text() {
        use daedalus_proto::StatusLevel;
        use daedalus_proto::workbench::{
            WidgetDefinition, WidgetDisplay, WidgetElement, WidgetInstance, WidgetResult,
            WorkbenchState, WorkspaceDocument,
        };

        let mut state = AppState::new();
        state.settings.begin(vec![]);
        state.settings.custom_supported = true;
        state.settings.open_custom_page();
        let mut document = WorkspaceDocument::new("Build".into());
        document.widgets.push(WidgetInstance {
            id: "build".into(),
            name: "Build".into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                display: WidgetDisplay {
                    elements: vec![WidgetElement::Status],
                    ..Default::default()
                },
                ..Default::default()
            }),
        });
        state.settings.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        });
        assert!(state.settings.custom.open_details(0));
        state.settings.custom.preview = Some(WidgetResult {
            label: "Ready".into(),
            level: StatusLevel::Ok,
            details: vec![("Log".into(), "Done".into())],
            observed_keys: Default::default(),
            element_values: Default::default(),
        });

        let tree = crate::accessibility::tree(&state, 580., 640., 1.);
        let detail = |index| {
            let target = control_id(&state.settings, Control::CustomDetail(index));
            &tree.nodes.iter().find(|(id, _)| *id == target).unwrap().1
        };
        let status = detail(0);
        assert_eq!(status.role(), Role::Label);
        assert_eq!(status.value(), Some("Status · Ready (OK)"));
        assert!(!status.is_disabled());
        assert!(!status.supports_action(Action::Focus));
        assert!(!status.supports_action(Action::Click));
        let reading = detail(1);
        assert_eq!(reading.role(), Role::Label);
        assert_eq!(reading.value(), Some("Log · Done"));
        assert!(!reading.is_disabled());
        assert!(!reading.supports_action(Action::Focus));
        assert!(!reading.supports_action(Action::Click));
    }

    #[test]
    fn assistive_edit_validates_and_launches_the_named_assignment() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::Add);
        set(&mut state, Control::Name, "日本語");
        assert!(matches!(
            click(&mut state, Control::Launch),
            Some(SettingsAction::None)
        ));
        let update = crate::accessibility::tree(&state, 320., 480., 1.);
        assert_eq!(
            update.focus,
            control_id(&state.settings, Control::Executable)
        );
        let field = &update
            .nodes
            .iter()
            .find(|(i, _)| *i == update.focus)
            .unwrap()
            .1;
        assert_eq!(field.invalid(), Some(Invalid::True));
        assert!(
            update
                .nodes
                .iter()
                .any(|(i, n)| Some(*i) == field.error_message() && n.role() == Role::Alert)
        );
        let focus_name = request(&state.settings, Control::Name, Action::Focus, None);
        settings_action(&mut state, &focus_name);
        let update = crate::accessibility::tree(&state, 320., 480., 1.);
        let field = &update
            .nodes
            .iter()
            .find(|(i, _)| *i == update.focus)
            .unwrap()
            .1;
        let selection = field.text_selection().unwrap();
        assert_eq!(
            (
                selection.anchor.character_index,
                selection.focus.character_index
            ),
            (0, 3)
        );
        set(&mut state, Control::Executable, "printf");
        click(&mut state, Control::AddArgument);
        set(&mut state, Control::Argument(0), "test");
        let Some(SettingsAction::Launch(entries, selected)) = click(&mut state, Control::Launch)
        else {
            panic!("expected launch");
        };
        assert_eq!(selected, [entries[0].id.clone()]);
        assert_eq!(entries[0].name, "日本語");
        assert_eq!(entries[0].argv, ["printf", "test"]);
    }

    #[test]
    fn argument_scrolling_exposes_current_rows_and_rejects_stale_remove_actions() {
        use winit::keyboard::{Key, NamedKey};

        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Codex));
        for value in ["", "one two", "three", "four"] {
            click(&mut state, Control::AddArgument);
            let field = state.settings.focus;
            set(&mut state, field, value);
        }
        state.settings.set_focus(Control::CloseSettings);
        assert!(
            state
                .settings
                .scroll_output_key(&Key::Named(NamedKey::End), 320., 480., 1.)
        );
        state.settings.set_focus(Control::Argument(3));
        let tree = crate::accessibility::tree(&state, 320., 480., 1.);
        assert_eq!(
            tree.focus,
            control_id(&state.settings, Control::Argument(3))
        );
        let stale = request(
            &state.settings,
            Control::DropArgument(3),
            Action::Click,
            None,
        );
        state.settings.set_focus(Control::CloseSettings);
        assert!(
            state
                .settings
                .scroll_output_key(&Key::Named(NamedKey::Home), 320., 480., 1.)
        );
        assert!(settings_action(&mut state, &stale).is_none());
        let first = request(&state.settings, Control::Argument(0), Action::Focus, None);
        settings_action(&mut state, &first);
        let tree = crate::accessibility::tree(&state, 320., 480., 1.);
        assert_eq!(
            tree.focus,
            control_id(&state.settings, Control::Argument(0))
        );
        click(&mut state, Control::DropArgument(1));
        let Some(SettingsAction::Save(entries)) = click(&mut state, Control::Save) else {
            panic!("expected save");
        };
        assert_eq!(entries[0].argv, ["codex", "", "three", "four"]);
    }

    #[test]
    fn a_previous_assignments_requests_cannot_change_the_current_draft() {
        let mut state = AppState::new();
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Codex));
        let old_remove = request(&state.settings, Control::Remove, Action::Click, None);
        click(&mut state, Control::AddAgent(DefaultAgent::Claude));
        assert!(settings_action(&mut state, &old_remove).is_none());
        let old_launch = request(&state.settings, Control::Launch, Action::Click, None);
        state.settings.begin(vec![]);
        click(&mut state, Control::AddAgent(DefaultAgent::Codex));
        assert!(settings_action(&mut state, &old_launch).is_none());
    }
}
