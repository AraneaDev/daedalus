use super::DaedalusApp;
use daedalus_proto::agent_bus::{EventKind, Request};
use daedalus_ui::agent_board::{self, Action, Details, Editor, EditorKind, Field};
use uuid::Uuid;

impl DaedalusApp {
    pub(super) fn open_task_details(&mut self, task: Uuid) {
        let panel = &mut self.state.agent_board;
        if panel
            .editor
            .as_ref()
            .is_some_and(|editor| editor.kind == EditorKind::NewGoal)
        {
            if panel
                .snapshot
                .as_ref()
                .and_then(|board| agent_board::task(board, task))
                .is_none()
            {
                return;
            }
            panel.editor = None;
        }
        if panel
            .attention_return
            .as_ref()
            .is_some_and(|target| !target.opens_task(task))
        {
            panel.attention_return = None;
        }
        panel.details = Some(Details::Task(task));
        panel.inspector_offset = 0.;
        panel.list_offset = 0.;
        panel.focused = Some(Action::CloseDetails);
    }

    pub(super) fn open_result_details(&mut self, sequence: u64) {
        let panel = &mut self.state.agent_board;
        panel.attention_return = None;
        panel.details = Some(Details::Result(sequence));
        panel.inspector_offset = 0.;
        panel.list_offset = 0.;
        panel.focused = Some(Action::CloseDetails);
    }

    pub(super) fn close_task_details(&mut self) {
        let panel = &mut self.state.agent_board;
        if let Some(Details::Cancel { task, .. }) = panel.details {
            panel.details = Some(Details::Task(task));
            panel.inspector_offset = 0.;
            panel.list_offset = 0.;
            panel.focused = Some(Action::CloseDetails);
        } else {
            panel.dismiss_details(true);
        }
    }

    pub(super) fn confirm_task_cancellation(&mut self, task: Uuid, redispatch: bool) {
        let panel = &mut self.state.agent_board;
        if let Some(stage) = panel
            .snapshot
            .as_ref()
            .and_then(|board| agent_board::stage(board, task))
        {
            panel.details = Some(Details::Cancel {
                task,
                redispatch,
                stage,
            });
            panel.inspector_offset = 0.;
            panel.list_offset = 0.;
            panel.focused = Some(Action::CloseDetails);
        }
    }

    pub(super) fn cancel_reviewed_task(&mut self, task: Uuid, redispatch: bool) {
        let panel = &mut self.state.agent_board;
        if let Some(Details::Cancel {
            task: reviewed,
            redispatch: reviewed_redispatch,
            stage,
        }) = panel.details
            && reviewed == task
            && reviewed_redispatch == redispatch
            && let Some(board) = &panel.snapshot
            && agent_board::cancellation_blocker(board, task, stage, redispatch).is_none()
            && let Some(brief) = agent_board::task(board, task)
            && let Some(from) = &board.orchestrator
        {
            panel.redispatch = redispatch.then_some(brief.clone());
            panel.cancel_stage = Some(stage);
            let request = Request::Cancel {
                from: from.clone(),
                task,
            };
            self.request_agent_board(request);
        }
    }

    pub(super) fn open_task_follow_up(&mut self, sequence: u64) {
        let panel = &mut self.state.agent_board;
        if let Some(EventKind::TaskFinished { task, result, .. }) =
            agent_board::result_event(panel, sequence)
            && let Some(board) = &panel.snapshot
        {
            let editor = Editor::follow_up(
                board,
                agent_board::retained_brief(panel, *task),
                Some(result.clone()),
            );
            panel.focused = Some(Action::ParticipantPicker(Field::To, editor.session));
            panel.editor = Some(editor);
            panel.list_offset = 0.;
        }
    }
}
