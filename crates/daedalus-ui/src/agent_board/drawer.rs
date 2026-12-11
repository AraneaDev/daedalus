//! The drawer over the work and the conversation. Each kind has a header (its status pill,
//! its title and "Close"), rows that scroll, and a fixed footer holding its decision: a
//! task's stage decisions, a revision's approval, an editor's submit, or the agent
//! drawer's message box.

use super::rows::{agent_drawer, editor_rows, mode_switch, task_drawer, team_dialog};
use super::{Action, Appearance, Cell, DraftMode, Drawer, EditorKind, PlanView, Rows, plans};
use crate::state::AppState;

/// What the drawer shows: its pinned header, its rows and its fixed footer.
pub(super) struct DrawerContent {
    pub header: Vec<Cell>,
    pub rows: Rows,
    pub footer: Option<(Vec<Cell>, FooterStyle)>,
    /// Rows take the height their text needs, rather than one row each.
    pub variable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterStyle {
    /// Decisions sized to their labels at the end of the row, the primary one last.
    Decisions,
    /// A goal's submit ends the form on the right.
    Submit,
    /// An editor's Back and Submit.
    Editor,
    /// The agent drawer's message box, with "Send message" at its end.
    Compose,
}

fn footer(cells: Vec<Cell>, style: FooterStyle) -> Option<(Vec<Cell>, FooterStyle)> {
    (!cells.is_empty()).then_some((cells, style))
}

/// The open drawer's content, laid out `columns` characters wide in `span` pixels.
pub(super) fn drawer_content(
    state: &AppState,
    columns: usize,
    span: f32,
    scale: f32,
) -> Option<DrawerContent> {
    let panel = &state.agent_board;
    if let Some(editor) = panel.editor.as_ref() {
        if editor.kind.is_plan() {
            if !panel.plans_supported {
                return None;
            }
            let (header, mut rows) = plans::plan_editor_rows(state, editor, columns);
            // The Start dialog's New goal mode: the mode switch on top, and "Create goal"
            // directly under its fields rather than at the foot of the drawer.
            if editor.kind == EditorKind::NewGoal {
                rows.insert(0, mode_switch(panel, DraftMode::NewGoal));
                return Some(DrawerContent {
                    header,
                    rows,
                    footer: None,
                    variable: true,
                });
            }
            let footer = matches!(
                rows.last().map(Vec::as_slice),
                Some([(_, _, Some(Action::Submit))])
            )
            .then(|| rows.pop())
            .flatten()
            .map(|submit| (submit, FooterStyle::Submit));
            return Some(DrawerContent {
                header,
                rows,
                footer,
                variable: false,
            });
        }
        let snapshot = panel.snapshot.as_ref()?;
        let (mut body, actions) = editor_rows(editor, state, snapshot, columns, span, scale);
        let header = if body.is_empty() {
            Vec::new()
        } else {
            body.remove(0)
        };
        return Some(DrawerContent {
            header,
            rows: body,
            footer: Some((actions, FooterStyle::Editor)),
            variable: false,
        });
    }
    if let Some(draft) = panel.team_dialog() {
        let narrow = span / scale < super::rows::TEAM_DIALOG_THREE_FIELDS;
        let dialog = team_dialog(panel, draft, narrow);
        return Some(DrawerContent {
            header: dialog.header,
            rows: dialog.rows,
            footer: footer(dialog.footer, FooterStyle::Decisions),
            variable: true,
        });
    }
    if panel.plans_supported {
        let view = match &panel.plans.view {
            Some(view) => Some((view.clone(), true)),
            None if !panel.supported => Some((PlanView::Overview, false)),
            None => None,
        };
        if let Some((view, closable)) = view {
            let (header, rows) = plans::view_rows(state, &view, columns, closable);
            return Some(DrawerContent {
                header,
                rows,
                footer: plans::revision_decisions(panel)
                    .and_then(|cells| footer(cells, FooterStyle::Decisions)),
                variable: false,
            });
        }
    }
    let snapshot = panel.snapshot.as_ref()?;
    if let Some(details) = panel.details {
        let drawer = task_drawer(
            state,
            panel,
            snapshot,
            details,
            columns,
            (span - 10. * scale).max(0.),
            scale,
        );
        return Some(DrawerContent {
            header: drawer.header,
            rows: drawer.rows,
            footer: footer(drawer.footer, FooterStyle::Decisions),
            variable: true,
        });
    }
    let Some(Drawer::Agent(name)) = panel.drawer() else {
        return None;
    };
    let drawer = agent_drawer(state, snapshot, &name, columns);
    Some(DrawerContent {
        header: drawer.header,
        rows: drawer.rows,
        footer: footer(drawer.footer, FooterStyle::Compose),
        variable: true,
    })
}

/// Whether a header lays out as a drawer header: pill, title, then its buttons.
pub(super) fn is_drawer_header(header: &[Cell]) -> bool {
    header.iter().any(|cell| cell.1 == Appearance::DrawerTitle)
}
