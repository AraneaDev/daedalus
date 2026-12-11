//! The Start dialog's team modes: the mode switch, the shape, the role rows with the names
//! their agents get, the goal, and what the last start did.

use crate::agent_board::{
    Action, AgentBoard, Appearance, Cell, DraftMode, RowField, Rows, TeamAction, TeamDraft,
    TeamField, TeamPicker, TeamShapes, button, control, label,
};
use daedalus_proto::agent_team::{
    self, AgentClient, MAX_EXTRA_AGENTS, Permissions, Place, RoleRow,
};
use daedalus_proto::board_copy;

/// The dialog's drawer: its header, its rows and its footer.
pub(in crate::agent_board) struct TeamDialog {
    pub header: Vec<Cell>,
    pub rows: Rows,
    pub footer: Vec<Cell>,
}

/// The segmented switch at the top of the Start dialog. Its team choice reads "Add agents
/// to the team" while a team runs.
pub(in crate::agent_board) fn mode_switch(panel: &AgentBoard, current: DraftMode) -> Vec<Cell> {
    let grow = if panel.running_team().is_some() {
        DraftMode::AddToTeam
    } else {
        DraftMode::Team
    };
    let mut cells = vec![label("", Appearance::LabelSized)];
    for mode in [DraftMode::NewGoal, grow, DraftMode::AddAgent] {
        let selected = current == mode;
        cells.push(control(
            mode.title(),
            Action::Team(TeamAction::Mode(mode)),
            if selected {
                Appearance::Selected
            } else {
                Appearance::Button
            },
        ));
    }
    cells
}

fn field(field: TeamField, value: &str) -> Cell {
    let caption = field.label();
    let text = if value.is_empty() {
        caption.to_string()
    } else {
        format!("{caption} · {value}")
    };
    control(
        text,
        Action::Team(TeamAction::Field(field)),
        Appearance::Input,
    )
}

fn picker(caption: &str, value: &str, which: TeamPicker) -> Cell {
    control(
        if value.is_empty() {
            caption.to_string()
        } else {
            format!("{caption} · {value}")
        },
        Action::Team(TeamAction::Picker(which)),
        Appearance::Input,
    )
}

fn choice(text: &str, action: TeamAction, selected: bool) -> Vec<Cell> {
    vec![control(
        text,
        Action::Team(action),
        if selected {
            Appearance::Selected
        } else {
            Appearance::Button
        },
    )]
}

/// A row field's choices, as wire value and label.
fn row_choices(row: &RoleRow, field: RowField) -> Vec<(String, String)> {
    match field {
        RowField::Client => AgentClient::ALL
            .into_iter()
            .map(|client| (client.id().into(), client.label().into()))
            .collect(),
        RowField::Model => row
            .client
            .model_suggestions()
            .iter()
            .map(|model| (model.to_string(), model.to_string()))
            .collect(),
        RowField::Count => (1..=agent_team::MAX_ROW_COUNT)
            .map(|count| (count.to_string(), count.to_string()))
            .collect(),
        RowField::Where => Place::ALL
            .into_iter()
            .map(|place| {
                let id = match place {
                    Place::Shared => "shared",
                    Place::Worktree => "worktree",
                };
                (id.into(), place.label().into())
            })
            .collect(),
        RowField::Permissions => Permissions::ALL
            .into_iter()
            .map(|permissions| {
                let id = match permissions {
                    Permissions::ClientDefault => "client_default",
                    Permissions::AutoApprove => "auto_approve",
                };
                (id.into(), permissions.label().into())
            })
            .collect(),
        RowField::Role | RowField::Lead => Vec::new(),
    }
}

fn row_value(row: &RoleRow, field: RowField) -> String {
    match field {
        RowField::Client => row.client.id().into(),
        RowField::Model => row.model.clone().unwrap_or_default(),
        RowField::Count => row.count.to_string(),
        RowField::Where => match row.place {
            Place::Shared => "shared".into(),
            Place::Worktree => "worktree".into(),
        },
        RowField::Permissions => match row.permissions {
            Permissions::ClientDefault => "client_default".into(),
            Permissions::AutoApprove => "auto_approve".into(),
        },
        RowField::Role => row.role.clone(),
        RowField::Lead => row.orchestrator.to_string(),
    }
}

/// One role row: its fields, the open picker's choices, and its agents' names.
/// The dialog width, in logical pixels, under which a role's fields go two to a row: three
/// leave a picker too little room for its caption and value.
pub(in crate::agent_board) const TEAM_DIALOG_THREE_FIELDS: f32 = 700.;

fn role_rows(rows: &mut Rows, draft: &TeamDraft, index: usize, first_name: usize, narrow: bool) {
    let row = &draft.rows[index];
    let removable = draft.rows.len() > 1;
    let mut line = vec![
        field(TeamField::Role(index), &row.role),
        picker(
            agent_team::FIELD_COUNT,
            &row.count.to_string(),
            TeamPicker::Row(index, RowField::Count),
        ),
    ];
    if removable {
        line.push(button(
            agent_team::REMOVE_ROLE,
            Action::Team(TeamAction::RemoveRow(index)),
        ));
    }
    rows.push(line);
    let mut models = vec![
        picker(
            agent_team::FIELD_CLIENT,
            row.client.label(),
            TeamPicker::Row(index, RowField::Client),
        ),
        field(TeamField::Model(index), row.model.as_deref().unwrap_or("")),
    ];
    let suggestions = control(
        agent_team::MODEL_SUGGESTIONS,
        Action::Team(TeamAction::Picker(TeamPicker::Row(index, RowField::Model))),
        if draft.picker == Some(TeamPicker::Row(index, RowField::Model)) {
            Appearance::Selected
        } else {
            Appearance::Button
        },
    );
    if narrow {
        rows.push(models);
        rows.push(vec![suggestions]);
    } else {
        models.push(suggestions);
        rows.push(models);
    }
    let mut settings = vec![
        picker(
            agent_team::FIELD_WHERE,
            row.place.label(),
            TeamPicker::Row(index, RowField::Where),
        ),
        picker(
            agent_team::FIELD_PERMISSIONS,
            row.permissions.label(),
            TeamPicker::Row(index, RowField::Permissions),
        ),
    ];
    let mut lead = None;
    if draft.mode.starts_team() {
        let control = control(
            agent_team::FIELD_LEAD,
            Action::Team(TeamAction::SetRow(
                index,
                RowField::Lead,
                (!row.orchestrator).to_string(),
            )),
            Appearance::Checkbox {
                checked: row.orchestrator,
            },
        );
        if narrow {
            lead = Some(control);
        } else {
            settings.push(control);
        }
    }
    rows.push(settings);
    // An open picker's choices follow its row, above a Lead checkbox that has a row of its own.
    if let Some(TeamPicker::Row(open, field)) = draft.picker
        && open == index
    {
        let current = row_value(row, field);
        for (value, text) in row_choices(row, field) {
            let selected = value == current;
            rows.push(choice(
                &text,
                TeamAction::SetRow(index, field, value),
                selected,
            ));
        }
    }
    rows.extend(lead.map(|lead| vec![lead]));
    for name in first_name..first_name + usize::from(row.count) {
        let Some(value) = draft.names.get(name) else {
            break;
        };
        rows.push(vec![field(TeamField::Name(name), value)]);
        if let Some(error) = draft.name_error(name) {
            rows.push(vec![label(
                error,
                Appearance::SectionStatus { failed: true },
            )]);
        }
    }
}

/// The dialog's rows for its team modes.
/// `narrow` puts a role's fields two to a row.
pub(in crate::agent_board) fn team_dialog(
    panel: &AgentBoard,
    draft: &TeamDraft,
    narrow: bool,
) -> TeamDialog {
    let header = vec![
        label(draft.mode.title(), Appearance::DrawerTitle),
        button(agent_team::CLOSE, Action::Team(TeamAction::Close)),
    ];
    let mut rows: Rows = vec![mode_switch(panel, draft.mode)];
    if let Some(error) = &draft.error {
        rows.push(vec![label(
            error,
            Appearance::SectionStatus { failed: true },
        )]);
    }
    let builtin = TeamShapes::builtin();
    let shapes = panel.team_shapes.as_ref().unwrap_or(&builtin);
    if draft.mode.starts_team() {
        rows.push(vec![picker(
            agent_team::FIELD_SHAPE,
            &draft.shape,
            TeamPicker::Shape,
        )]);
        if draft.picker == Some(TeamPicker::Shape) {
            for shape in shapes.all() {
                rows.push(choice(
                    &shape.name,
                    TeamAction::Shape(shape.name.clone()),
                    shape.name == draft.shape,
                ));
            }
        }
    }
    let mut first_name = 0;
    for index in 0..draft.rows.len() {
        role_rows(&mut rows, draft, index, first_name, narrow);
        first_name += usize::from(draft.rows[index].count);
    }
    rows.push(vec![
        label("", Appearance::LabelSized),
        button(agent_team::ADD_ROLE, Action::Team(TeamAction::AddRow)),
    ]);
    if draft.mode.starts_team() {
        rows.push(vec![field(TeamField::Goal, &draft.goal)]);
        rows.push(vec![picker(
            agent_team::FIELD_EXTRA_AGENTS,
            &draft.extra_agents.to_string(),
            TeamPicker::Extra,
        )]);
        if draft.picker == Some(TeamPicker::Extra) {
            for extra in 0..=MAX_EXTRA_AGENTS {
                rows.push(choice(
                    &extra.to_string(),
                    TeamAction::SetExtra(extra),
                    extra == draft.extra_agents,
                ));
            }
        }
        let mut save = vec![
            field(TeamField::ShapeName, &draft.shape_name),
            button(
                agent_team::SAVE_AS_SHAPE,
                Action::Team(TeamAction::SaveShape(draft.shape_name.clone())),
            ),
        ];
        let confirming = draft
            .confirm_delete
            .as_ref()
            .filter(|name| **name == draft.shape && shapes.is_saved(name));
        if confirming.is_none() && shapes.is_saved(&draft.shape) {
            save.push(control(
                agent_team::DELETE_SHAPE,
                Action::Team(TeamAction::DeleteShape(draft.shape.clone())),
                Appearance::Danger,
            ));
        }
        rows.push(save);
        // Deleting a shape takes a second step: Keep, or Delete with its name.
        if let Some(name) = confirming {
            rows.push(vec![
                label("", Appearance::LabelSized),
                button(board_copy::KEEP, Action::Team(TeamAction::KeepShape)),
                control(
                    agent_team::delete_shape_confirm(name),
                    Action::Team(TeamAction::ConfirmDeleteShape(name.clone())),
                    Appearance::Danger,
                ),
            ]);
        }
    }
    let board = panel.snapshot.as_ref();
    for outcome in &draft.outcomes {
        let started = draft.started(outcome, board);
        rows.push(vec![label(
            agent_team::outcome_line(outcome, started),
            if started {
                Appearance::Muted
            } else {
                Appearance::SectionStatus { failed: true }
            },
        )]);
    }
    for note in &draft.notes {
        rows.push(vec![label(
            note,
            Appearance::SectionStatus { failed: true },
        )]);
    }
    let footer = if draft.outcomes.is_empty() {
        vec![
            label(draft.summary(), Appearance::Muted),
            control(
                agent_team::START,
                Action::Team(TeamAction::Submit),
                Appearance::Primary,
            ),
        ]
    } else if !draft.failed(board).is_empty() {
        vec![control(
            agent_team::RETRY_FAILED,
            Action::Team(TeamAction::RetryFailed),
            Appearance::Primary,
        )]
    } else {
        Vec::new()
    };
    TeamDialog {
        header,
        rows,
        footer,
    }
}
