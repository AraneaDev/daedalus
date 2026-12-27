use super::{
    ACTIONS, CLOSE, CLOSE_TERMINAL, FAILURE_RECIPIENTS, LOCAL_ACTION, NEW_WORKSPACE, PICKER,
    SEARCH, SETTINGS, SETUP_REVIEW, STOP_WORKSPACE, TerminalControls, WORKTREE,
};
use super::{
    close_terminal, close_workspace, local_action, named, search, settings, setup_review,
    stop_workspace, workspace_form, worktree,
};
use accesskit::{Node, NodeId, Role};
use daedalus_ui::layout::Rect;
use daedalus_ui::state::{ActiveOverlay, AppState};

const RELEASE_NOTES: NodeId = NodeId(46);
const FEEDBACK: NodeId = NodeId(50);

pub(super) fn describe(state: &AppState) -> Option<(NodeId, Node)> {
    let overlay = state.active_overlay();
    if let Some(prompt) = &state.local_prompt.prompt {
        let mut dialog = named(Role::Dialog, prompt.title());
        dialog.set_modal();
        dialog.set_description(format!(
            "{}. {} Control+Enter: {}. Escape to decline.",
            prompt.requester_label(),
            prompt.target(),
            prompt.approval_label()
        ));
        return Some((LOCAL_ACTION, dialog));
    }
    if overlay == Some(ActiveOverlay::Feedback) {
        use daedalus_ui::state::feedback::{DESTINATION, HINT};
        let draft = state.feedback.as_ref()?;
        let mut dialog = named(Role::Dialog, draft.title());
        dialog.set_modal();
        dialog.set_description(format!(
            "{DESTINATION}. {} Tab to choose an action. Escape cancels.",
            draft.notice.unwrap_or(HINT)
        ));
        return Some((FEEDBACK, dialog));
    }
    if overlay == Some(ActiveOverlay::ReleaseNotes) {
        let notes = state.release_notes.as_ref()?;
        let mut dialog = named(Role::Dialog, &notes.title);
        dialog.set_modal();
        dialog.set_description(format!(
            "{}. Use Up and Down to scroll. Escape closes.",
            notes.text
        ));
        return Some((RELEASE_NOTES, dialog));
    }
    if overlay == Some(ActiveOverlay::StopWorkspace) {
        let title = state.stopping_workspace_title();
        let mut dialog = named(Role::Dialog, title.as_deref().unwrap_or("Stop workspace?"));
        dialog.set_modal();
        dialog.set_description(state.stopping_workspace_notice().unwrap_or_default());
        return Some((STOP_WORKSPACE, dialog));
    }
    let (id, label, description) = if overlay == Some(ActiveOverlay::FailureRecipients)
        && let Some(choices) = state.failure_recipients()
    {
        (
            FAILURE_RECIPIENTS,
            choices.title(),
            format!(
                "{} Selected {}, {} of {}. Use Up and Down to choose a recipient, Enter to confirm, or Escape to cancel.",
                if choices.report_revision.is_none() {
                    daedalus_ui::state::FAILURE_FORWARD_SCOPE
                } else {
                    ""
                },
                state.failure_recipient_label(choices.agents[choices.selected]),
                choices.selected + 1,
                choices.agents.len()
            ),
        )
    } else if overlay == Some(ActiveOverlay::SetupReview) {
        (
            SETUP_REVIEW,
            "Review setup",
            format!(
                "{} on {}. {}",
                state.setup_review.name,
                state.setup_review.host(),
                state.setup_review.detail()
            ),
        )
    } else if overlay == Some(ActiveOverlay::Settings) {
        (
            SETTINGS,
            state.settings.dialog_title(),
            state.settings.heading(),
        )
    } else if overlay == Some(ActiveOverlay::WorkspaceForm) {
        (
            NEW_WORKSPACE,
            state.workspace_form.heading(),
            if state.workspace_form.submitting() {
                "Checking project on the daemon host. Escape dismisses this dialog.".into()
            } else if state.workspace_form.name_is_fixed() {
                "This folder uses the existing workspace name. Enter reviews the environment. Escape cancels.".into()
            } else {
                "Enter a project folder. The workspace name defaults to the folder name. Enter reviews the environment. Escape cancels.".into()
            },
        )
    } else if overlay == Some(ActiveOverlay::AgentPicker) {
        (
            PICKER,
            "Add agent",
            format!(
                "Selected {}. Use Up and Down to choose, Enter to add, Shift+Enter to replace the current agent, or Escape to cancel.",
                state.picker.option_label(state.picker.selected_index)
            ),
        )
    } else if overlay == Some(ActiveOverlay::ActionPalette) {
        let selection = state.action_palette.manifest_actions.get(state.action_palette.selected_index).map_or_else(
            || "No actions configured for this workspace.".to_string(),
            |action| format!("Selected {}. Use Up and Down to choose, Enter to run, or Escape to cancel.", action.label),
        );
        if state.action_palette.inbox_sign_in_cancelled {
            (
                ACTIONS,
                "Sign-in cancelled",
                "Connection lost. Escape to dismiss.".into(),
            )
        } else if state.action_palette.inbox_password.is_some() {
            (
                ACTIONS,
                "Personal inbox credential",
                "Enter to sign in or Escape to cancel.".into(),
            )
        } else if state.action_palette.inbox {
            (
                ACTIONS,
                state.inbox.heading(),
                if state.action_palette.commands.is_empty() {
                    "No agents need you. Escape closes.".to_string()
                } else {
                    format!(
                        "{}. Up and Down choose an item. Enter opens it. Escape closes.",
                        state.inbox_hint()
                    )
                },
            )
        } else if state.action_palette.global {
            (
                ACTIONS,
                "Command palette",
                "Search commands, use Up and Down to choose, Enter to run, or Escape to close."
                    .into(),
            )
        } else if state.action_palette.is_replace_agent_picker() {
            (
                ACTIONS,
                "Replace agent",
                "Use Up and Down to choose, Enter to replace the selected agent, or Escape to close.".into(),
            )
        } else if state.action_palette.image_upload.is_some() {
            (
                ACTIONS,
                "Paste PNG path",
                "Confirm the workspace and terminal before uploading to the daemon.".into(),
            )
        } else if let Some(machine) = &state.action_palette.machine_picker {
            (ACTIONS, machine.title, machine.hint.into())
        } else if let Some(task) = &state.action_palette.task_picker {
            (ACTIONS, task.labels().0, task.labels().1.into())
        } else if state.action_palette.is_plugins() {
            (
                ACTIONS,
                "Local plugins",
                "Use Up and Down to choose, Enter to select or Escape to close.".into(),
            )
        } else if state.action_palette.is_automation() {
            (
                ACTIONS,
                "Automation and helpers",
                "Use Up and Down to review rules and helpers, Enter to choose, or Escape to close."
                    .into(),
            )
        } else if state.action_palette.is_recovery() {
            (ACTIONS,"Recovery","Use Up and Down to review saved terminals and read-only history, Enter to choose, or Escape to close.".into())
        } else if state.action_palette.is_files() {
            (
                ACTIONS,
                "Files",
                "Use Up and Down to scroll, Enter to open, or Escape to close.".into(),
            )
        } else if state.action_palette.is_workspace_activity() {
            (
                ACTIONS,
                "Workspace activity",
                "Use Up and Down to scroll activity, Enter to activate a row, or Escape to close."
                    .into(),
            )
        } else if state.action_palette.is_saved_runner_picker() {
            (
                ACTIONS,
                "Saved runners",
                "Use Up and Down to choose, Enter to start, or Escape to close.".into(),
            )
        } else if state.action_palette.is_workspace_actions_picker() {
            (
                ACTIONS,
                "Workspace actions",
                "Use Up and Down to choose, Enter to open, or Escape to close.".into(),
            )
        } else if state.action_palette.is_terminal_actions_picker() {
            (
                ACTIONS,
                "Terminal actions",
                "Use Up and Down to choose, Enter to run, or Escape to close.".into(),
            )
        } else if state.action_palette.session_actions.is_some() {
            (
                ACTIONS,
                "Workspace sessions",
                "Choose a session to launch or stop.".into(),
            )
        } else {
            (ACTIONS, "Project actions", selection)
        }
    } else if overlay == Some(ActiveOverlay::Worktree) {
        (
            WORKTREE,
            "New Git worktree",
            "Enter to create. Escape to cancel.".to_owned(),
        )
    } else if overlay == Some(ActiveOverlay::CloseWorkspace) {
        let modal = &state.close_modal;
        let mut detail = vec![modal.workspace_name.clone()];
        if let Some(branch) = &modal.branch {
            detail.push(format!("Branch {branch}"));
        }
        if modal.is_dirty {
            detail.push("Worktree has uncommitted changes".to_owned());
        }
        if let Some(feedback) = state.close_workspace_feedback() {
            detail.push(feedback.into());
        }
        detail.push(if modal.submitting {
            "Closing workspace.".to_owned()
        } else {
            "Choose an action. Escape to cancel.".to_owned()
        });
        (
            CLOSE,
            if modal.group.is_some() {
                "Close workspace group?"
            } else {
                "Close workspace?"
            },
            detail.join(". "),
        )
    } else if overlay == Some(ActiveOverlay::CloseTerminal) {
        let target = state.closing_terminal_label();
        let notice = state.closing_terminal_notice();
        let description =
            target.map_or_else(|| notice.to_owned(), |name| format!("{name}. {notice}"));
        (CLOSE_TERMINAL, "Close terminal?", description)
    } else if let Some(search) = &state.search {
        let mut detail = if search.query.is_empty() {
            "Type a search query.".to_string()
        } else {
            format!("Query: {}.", search.query)
        };
        if let Some(result) = search.result_label() {
            detail.push_str(&format!(" {result}."));
        }
        let case = if search.case_sensitive { "on" } else { "off" };
        let enter_hint = if search.error.is_some() {
            "Enter to retry search."
        } else {
            "Enter for next match."
        };
        detail.push_str(&format!(" Match case {case}. F4 toggles match case. {enter_hint} Shift+Enter for previous match. Escape to close."));
        let mut node = named(Role::Search, "Search pane");
        node.set_description(detail);
        return Some((SEARCH, node));
    } else {
        return None;
    };
    let mut node = named(Role::Dialog, label);
    node.set_modal();
    node.set_description(description);
    Some((id, node))
}

pub(super) fn append(
    state: &AppState,
    (id, mut node): (NodeId, Node),
    nodes: &mut Vec<(NodeId, Node)>,
    (width, height, scale): (f32, f32, f32),
    controls: &mut TerminalControls,
    search_geometry: (Option<Rect>, Option<u16>),
) -> NodeId {
    let focus = match id {
        RELEASE_NOTES => {
            let notes = state.release_notes.as_ref().expect("visible release notes");
            let close = controls.register_release_notes(notes.session);
            let (frame, [_, rect]) =
                daedalus_ui::layout::overlays::confirmation_rects(width, height, scale);
            node.set_bounds(super::bounds(frame));
            let mut button = named(Role::Button, "Close");
            button.set_bounds(super::bounds(rect));
            button.add_action(accesskit::Action::Click);
            node.push_child(close);
            nodes.push((close, button));
            close
        }
        FEEDBACK => {
            use daedalus_ui::state::feedback::{Control, Layout};
            let draft = state.feedback.as_ref().expect("visible draft");
            let layout = Layout::new(width, height, scale);
            let mut selected = id;
            for (index, (control, rect)) in [(Control::Editor, layout.editor)]
                .into_iter()
                .chain(layout.buttons)
                .enumerate()
            {
                let child = NodeId(FEEDBACK.0 + index as u64 + 1);
                let mut field = if control == Control::Editor {
                    let mut field = named(Role::MultilineTextInput, control.label());
                    field.set_value(draft.text());
                    field
                } else {
                    named(Role::Button, control.label())
                };
                field.set_bounds(super::bounds(rect));
                node.push_child(child);
                nodes.push((child, field));
                if control == draft.focus {
                    selected = child;
                }
            }
            selected
        }
        LOCAL_ACTION => {
            local_action::append(state, &mut node, nodes, (width, height, scale), controls)
        }
        SETUP_REVIEW => setup_review::fields(
            &state.setup_review,
            &mut node,
            nodes,
            daedalus_ui::setup_review::modal_rect(width, height, scale),
            scale,
        ),
        SETTINGS => settings::fields(
            state,
            &mut node,
            nodes,
            state.settings.modal_rect(width, height, scale),
            scale,
        ),
        NEW_WORKSPACE => workspace_form::workspace_fields(
            &state.workspace_form,
            &mut node,
            nodes,
            state.workspace_form.modal_rect(width, height, scale),
        ),
        WORKTREE => {
            worktree::append_fields(state, &mut node, nodes, (width, height, scale), controls)
        }
        CLOSE => {
            close_workspace::append_fields(state, &mut node, nodes, width, height, scale, controls)
        }
        CLOSE_TERMINAL => {
            close_terminal::append(state, &mut node, nodes, (width, height, scale), controls)
        }
        STOP_WORKSPACE => {
            stop_workspace::append(state, &mut node, nodes, (width, height, scale), controls)
        }
        FAILURE_RECIPIENTS | PICKER | ACTIONS => {
            controls.append_choices(state, id, &mut node, nodes, (width, height, scale))
        }
        SEARCH => search::append(
            state,
            &mut node,
            nodes,
            search_geometry.0,
            search_geometry.1,
            controls,
        ),
        _ => id,
    };
    nodes.push((id, node));
    focus
}
