use super::super::{invalid, require_text};
use super::check_team;
use daedalus_proto::ProtoError;
use daedalus_proto::agent_plan::{ArtifactKind, Plan, TaskResult, TaskSpec};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path};

const TASK_LIMIT: usize = 16;

pub(super) fn validate_graph(plan: &Plan, tasks: &[TaskSpec]) -> Result<(), ProtoError> {
    if tasks.is_empty() || tasks.len() > TASK_LIMIT {
        return Err(invalid(format!(
            "A proposal must contain 1–{TASK_LIMIT} tasks"
        )));
    }
    let mut graph = HashMap::new();
    for task in tasks {
        if task.id.is_empty()
            || task.id.len() > 64
            || !task
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return Err(invalid(
                "Task IDs must use 1–64 letters, digits, dots, underscores, or hyphens",
            ));
        }
        if graph.insert(task.id.as_str(), &task.dependencies).is_some() {
            return Err(invalid("Task IDs must be unique"));
        }
        check_team(plan, &task.assignee)?;
        require_text("Task goal", &task.goal, 2048)?;
        require_text("Completion criteria", &task.done_when, 1024)?;
        if task.expected_outputs.len() > 8 {
            return Err(invalid("A task can declare up to eight expected outputs"));
        }
        for output in &task.expected_outputs {
            require_text("Expected output", output, 256)?;
        }
    }
    for dependencies in graph.values() {
        let mut unique = HashSet::new();
        if dependencies.len() > TASK_LIMIT
            || dependencies
                .iter()
                .any(|id| !graph.contains_key(id.as_str()) || !unique.insert(id))
        {
            return Err(invalid(
                "Task prerequisites must refer to distinct IDs in this proposal",
            ));
        }
    }
    let mut visited = HashSet::new();
    loop {
        let before = visited.len();
        for (&id, dependencies) in &graph {
            if dependencies.iter().all(|id| visited.contains(id.as_str())) {
                visited.insert(id);
            }
        }
        if visited.len() == graph.len() {
            return Ok(());
        }
        if visited.len() == before {
            return Err(invalid("Task prerequisites contain a cycle"));
        }
    }
}

pub(super) fn validate_result(result: &TaskResult) -> Result<(), ProtoError> {
    require_text("Result summary", &result.summary, 1024)?;
    if result.artifacts.len() > 8 {
        return Err(invalid("A result can reference up to eight artifacts"));
    }
    for artifact in &result.artifacts {
        require_text("Artifact value", &artifact.value, 512)?;
        match artifact.kind {
            ArtifactKind::GitCommit => {
                if !matches!(artifact.value.len(), 40 | 64)
                    || !artifact.value.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(invalid(
                        "A Git commit reference must specify the full hexadecimal object ID",
                    ));
                }
            }
            ArtifactKind::WorkspacePath => {
                let path = Path::new(&artifact.value);
                if artifact.value.contains(['\\', ':'])
                    || !path
                        .components()
                        .any(|part| matches!(part, Component::Normal(_)))
                    || path
                        .components()
                        .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
                {
                    return Err(invalid(
                        "Use forward-slash paths relative to the workspace with no parent traversal",
                    ));
                }
            }
            ArtifactKind::TestSummary => {}
        }
    }
    Ok(())
}
