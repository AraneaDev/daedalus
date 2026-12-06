use super::DaedalusApp;
use daedalus_ui::agent_board::Field;

impl DaedalusApp {
    pub(crate) fn handle_agent_board_accessibility(
        &mut self,
        layout: &daedalus_ui::layout::WorkspaceLayout,
        request: &accesskit::ActionRequest,
    ) -> bool {
        if self.state.active_overlay().is_some() {
            return false;
        }
        if let Some((region, scroll, offset)) =
            crate::accessibility::agent_board_scroll_request(&self.state, layout, request)
        {
            self.scroll_agent_board(region, scroll, offset);
        } else if let Some(action) =
            crate::accessibility::agent_board_action(&self.state, layout, request)
        {
            if request.action == accesskit::Action::Focus {
                self.focus_agent_board(action);
            } else {
                self.activate_agent_board(action);
            }
        } else {
            return false;
        }
        true
    }

    pub(super) fn copy_agent_board_selection(&mut self, field: Field, cut: bool) {
        let Some(editor) = self.state.agent_board.editor.as_ref() else {
            return;
        };
        let selection = editor.selection(field);
        if selection.is_empty() {
            return;
        }
        let text = editor.value(field)[selection].to_owned();
        let copied = self.write_clipboard_text(text);
        if let Some(editor) = self.state.agent_board.editor.as_mut() {
            match copied {
                Ok(()) if cut => editor.delete(field),
                Ok(()) => {}
                Err(error) => editor.error = Some(error),
            }
        }
    }
}
