mod close_dialogs;
mod forms;
mod picker;
mod settings;
mod worktree;

use super::{
    QuadInstance, Rect, Rgba, Theme, WorkspaceLayout, push_control, push_focus_underline,
    selection_background,
};
use crate::layout::overlays::{search_case_box, search_control_rect, search_controls};
use crate::state::{ActiveOverlay, AppState};

fn push_modal_frame(
    quads: &mut Vec<QuadInstance>,
    modal: Rect,
    screen: (f32, f32),
    theme: &Theme,
    border_w: f32,
    divider_y: f32,
) {
    quads.push(QuadInstance::from_xywh(
        0.0,
        0.0,
        screen.0,
        screen.1,
        Rgba::new(0.0, 0.0, 0.0, 0.55),
    ));
    quads.push(
        QuadInstance::new(modal, theme.picker_bg.with_alpha(1.0)).rounded(
            6.0 * border_w,
            0.0,
            0.12,
        ),
    );
    quads.push(QuadInstance::new(modal, theme.border_unfocused).rounded(
        6.0 * border_w,
        border_w,
        0.0,
    ));
    quads.push(QuadInstance::from_xywh(
        modal.x + border_w,
        modal.y + divider_y,
        (modal.width - 2.0 * border_w).max(0.0),
        border_w,
        theme.border_unfocused,
    ));
}

struct OverlayQuads<'a> {
    quads: &'a mut Vec<QuadInstance>,
    state: &'a AppState,
    theme: &'a Theme,
    screen: (f32, f32),
    s: f32,
    border_w: f32,
}

pub(super) fn collect_overlay_quads(
    quads: &mut Vec<QuadInstance>,
    state: &AppState,
    layout: &WorkspaceLayout,
    theme: &Theme,
    screen: (f32, f32),
    s: f32,
    border_w: f32,
) {
    if let Some(panel) = layout.preview_panel(state)
        && let Some(tab) = state.image_preview_tab()
    {
        super::image_preview::draw(quads, panel, &tab.image, theme, s);
    }
    let mut output = OverlayQuads {
        quads,
        state,
        theme,
        screen,
        s,
        border_w,
    };
    match state.active_overlay() {
        Some(ActiveOverlay::FailureRecipients) => {
            if let Some(choices) = state.failure_recipients() {
                output.failure_recipients(choices);
            } else {
                output.inline(layout);
            }
        }
        Some(ActiveOverlay::SetupReview) => output.setup_review(),
        Some(ActiveOverlay::WorkspaceForm) => output.workspace_form(),
        Some(ActiveOverlay::Settings) => output.settings(),
        Some(overlay @ (ActiveOverlay::ActionPalette | ActiveOverlay::AgentPicker)) => {
            output.picker(overlay)
        }
        Some(ActiveOverlay::Worktree) => output.worktree(),
        Some(ActiveOverlay::CloseWorkspace) => output.close_workspace(),
        Some(ActiveOverlay::CloseTerminal) => output.close_terminal(),
        Some(ActiveOverlay::StopWorkspace) => output.stop_workspace(),
        Some(ActiveOverlay::Feedback) => output.feedback(),
        Some(ActiveOverlay::ReleaseNotes) => output.prompt_panel(true),
        Some(ActiveOverlay::LocalAction) => output.prompt_panel(false),
        _ => output.inline(layout),
    }
}

fn push_picker_selection(quads: &mut Vec<QuadInstance>, rect: Rect, theme: &Theme, scale: f32) {
    quads.push(QuadInstance::new(rect, selection_background(theme)));
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.y,
        (2.0 * scale).min(rect.width),
        rect.height,
        theme.border_focused,
    ));
}

impl OverlayQuads<'_> {
    fn feedback(&mut self) {
        use crate::state::feedback::{Control, Layout};
        let Some(draft) = &self.state.feedback else {
            return;
        };
        let layout = Layout::new(self.screen.0, self.screen.1, self.s);
        let s = layout.scale;
        push_modal_frame(
            self.quads,
            layout.modal,
            self.screen,
            self.theme,
            self.border_w,
            39. * s,
        );
        for (control, rect) in [(Control::Editor, layout.editor)]
            .into_iter()
            .chain(layout.buttons)
        {
            let focused = draft.focus == control;
            let border = if focused {
                self.theme.border_focused
            } else {
                self.theme.border_unfocused
            };
            push_control(
                self.quads,
                rect,
                self.theme.bg_header,
                border,
                self.border_w,
                4. * s,
            );
            if focused && control != Control::Editor {
                push_focus_underline(self.quads, rect, s, self.theme.border_focused);
            }
        }
    }

    fn inline(&mut self, layout: &WorkspaceLayout) {
        let Self {
            quads,
            state,
            theme,
            s,
            border_w,
            ..
        } = self;
        let (s, border_w) = (*s, *border_w);
        if let Some(ref search) = state.search
            && let Some(bar) = layout.terminal_search_bar(state, s)
        {
            push_control(
                quads,
                bar,
                theme.picker_bg.with_alpha(1.0),
                theme.border_unfocused,
                border_w,
                5. * s,
            );
            let [_, _, case] = search_controls(bar);
            let ink = if search.case_sensitive {
                theme.border_focused
            } else {
                theme.border_unfocused
            };
            let fill = if search.case_sensitive {
                ink
            } else {
                theme.bg_pane
            };
            push_control(quads, search_case_box(case, s), fill, ink, border_w, 2. * s);
            push_focus_underline(
                quads,
                search_control_rect(bar, search.focused_control()),
                s,
                theme.text_muted,
            );
        }
    }
}
