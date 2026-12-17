use super::edits::SplitEdit;
use daedalus_proto::{PaneId, task_tree::PaneDestination};
use daedalus_ui::state::tasks::{TaskChoice, TaskPrompt};

pub(super) enum Submission {
    Direct(TaskChoice),
    Place(PaneDestination),
    Shell(Option<String>),
    Labels(PaneId, u64, Vec<String>),
    Create(String),
    WorkspaceTitle(String),
    Name(PaneId, String),
    Edit(SplitEdit),
}

pub(super) fn validate_task_prompt(
    prompt: TaskPrompt,
    raw: &str,
) -> Result<Submission, &'static str> {
    use TaskPrompt::*;
    let query = raw.trim();
    let ratio = || {
        query
            .parse::<u16>()
            .ok()
            .filter(|v| (15..=85).contains(v))
            .ok_or("Enter a number between 15 and 85")
    };
    let invalid_name = "Enter a name of 1–120 characters";
    match prompt {
        Directory if raw.is_empty() || raw.chars().count() >= 240 => {
            Err("Enter a directory shorter than 240 characters")
        }
        Directory => Ok(Submission::Shell(Some(raw.to_owned()))),
        Labels(..) if raw.chars().count() > daedalus_ui::state::tasks::LABEL_INPUT_LIMIT => {
            Err("Enter up to eight labels in 334 characters")
        }
        Labels(id, revision) => Ok(Submission::Labels(
            id,
            revision,
            query
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        )),
        Ratio => Ok(Submission::Edit(SplitEdit::Ratio(ratio()?))),
        PlaceSplit(workspace_id, revision, neighbor, direction) => {
            Ok(Submission::Place(PaneDestination::Split {
                workspace_id,
                revision,
                neighbor,
                direction,
                ratio: ratio()?,
            }))
        }
        WorkspaceTitle | Rename | Name(_)
            if query.chars().count() > 120 || query.chars().any(char::is_control) =>
        {
            Err(invalid_name)
        }
        WorkspaceTitle => Ok(Submission::WorkspaceTitle(query.to_owned())),
        Rename => Ok(Submission::Edit(SplitEdit::Rename(query.to_owned()))),
        Name(id) => Ok(Submission::Name(id, query.to_owned())),
        PlaceWorkspace | PlaceTab(..) | Create
            if query.is_empty() || query.chars().count() > 120 =>
        {
            Err(invalid_name)
        }
        PlaceWorkspace => Ok(Submission::Place(PaneDestination::NewWorkspace {
            name: query.to_owned(),
        })),
        PlaceTab(workspace_id, revision) => Ok(Submission::Place(PaneDestination::NewTab {
            workspace_id,
            revision,
            name: query.to_owned(),
        })),
        Create => Ok(Submission::Create(query.to_owned())),
    }
}
