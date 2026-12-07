use super::model::PlanAction;
use super::plan_queries::{find_plan, recovery_candidates};
use super::{Action, AgentBoard, Editor, EditorKind};
use uuid::Uuid;

/// Selection state of the open plan editor (new goal or plan recovery).
impl AgentBoard {
    pub fn toggle_lead_picker(&mut self, session: Uuid) {
        if let Some(editor) = plan_editor(self, session)
            && editor.kind == EditorKind::NewGoal
        {
            editor.plan_lead_open = !editor.plan_lead_open;
            self.focused = Some(Action::Plan(PlanAction::GoalLeadPicker(session)));
        }
    }

    pub fn select_lead(&mut self, session: Uuid, name: String) {
        if online(self, &name)
            && let Some(editor) = plan_editor(self, session)
            && editor.kind == EditorKind::NewGoal
            && editor.plan_lead_open
        {
            // The previous lead becomes available for explicit teammate selection.
            editor.plan_team.retain(|member| *member != name);
            editor.plan_lead = name;
            editor.plan_lead_open = false;
            self.focused = Some(Action::Plan(PlanAction::GoalLeadPicker(session)));
        }
    }

    pub fn toggle_teammate(&mut self, session: Uuid, name: String) {
        let available = online(self, &name);
        if let Some(editor) = plan_editor(self, session)
            && editor.kind == EditorKind::NewGoal
            && editor.plan_lead != name
        {
            if let Some(index) = editor.plan_team.iter().position(|member| *member == name) {
                editor.plan_team.remove(index);
            } else if available {
                editor.plan_team.push(name.clone());
            }
            self.focused = if available {
                Some(Action::Plan(PlanAction::ToggleTeammate(session, name)))
            } else {
                Some(Action::CancelEdit)
            };
        }
    }

    pub fn select_assignee(&mut self, session: Uuid, assignee: Option<String>) {
        if self.assignee_eligible(assignee.as_deref())
            && let Some(editor) = plan_editor(self, session)
            && matches!(editor.kind, EditorKind::RecoverPlan { .. })
        {
            editor.plan_assignee = assignee.clone();
            self.focused = Some(Action::Plan(PlanAction::SelectAssignee(session, assignee)));
        }
    }

    pub fn toggle_confirmed(&mut self, session: Uuid) {
        if let Some(editor) = plan_editor(self, session)
            && matches!(
                editor.kind,
                EditorKind::RecoverPlan {
                    needs_confirmation: true,
                    ..
                } | EditorKind::ConfirmPlanStopped(_)
            )
        {
            editor.plan_confirmed = !editor.plan_confirmed;
            self.focused = Some(Action::Plan(PlanAction::ConfirmStopped(session)));
        }
    }

    /// No assignee is always eligible; a named one must be a recovery
    /// candidate for the plan the editor recovers.
    pub fn assignee_eligible(&self, assignee: Option<&str>) -> bool {
        assignee.is_none_or(|name| {
            self.editor.as_ref().is_some_and(|editor| {
                let EditorKind::RecoverPlan { plan_id, .. } = editor.kind else {
                    return false;
                };
                self.plans.board.as_ref().is_some_and(|board| {
                    find_plan(board, plan_id).is_some_and(|plan| {
                        recovery_candidates(board, plan).any(|candidate| candidate.name == name)
                    })
                })
            })
        })
    }
}

fn online(panel: &AgentBoard, name: &str) -> bool {
    panel.plans.board.as_ref().is_some_and(|board| {
        board
            .participants
            .iter()
            .any(|member| member.online && member.name == name)
    })
}

fn plan_editor(panel: &mut AgentBoard, session: Uuid) -> Option<&mut Editor> {
    if panel.plans.busy() {
        return None;
    }
    panel
        .editor
        .as_mut()
        .filter(|editor| editor.session == session)
}
