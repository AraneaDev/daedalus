use super::{AppState, ChromeLineSpec, Rect, TextRenderer, Theme, WorkspaceLayout};
use crate::agent_board::{Action, Appearance, Item, Tab, header_button};
use crate::renderer::{QuadInstance, approval_style};
use std::sync::LazyLock;

const TAB_ICON_SIZE: f32 = 12.;
const TAB_ICON_GAP: f32 = 6.;

// The browser draws these same rectangles as SVGs. Parse the bundled geometry once.
static TAB_ICONS: LazyLock<[Vec<[u8; 4]>; 4]> = LazyLock::new(|| {
    [
        include_str!("../../../../../assets/workbench-icons/tasks.svg"),
        include_str!("../../../../../assets/workbench-icons/participants.svg"),
        include_str!("../../../../../assets/workbench-icons/inbox.svg"),
        include_str!("../../../../../assets/workbench-icons/activity.svg"),
    ]
    .map(|svg| {
        svg.lines()
            .map(str::trim)
            .filter(|line| line.starts_with("<rect "))
            .map(|line| {
                let mut values = line.split('"').skip(1).step_by(2);
                std::array::from_fn(|_| {
                    values
                        .next()
                        .and_then(|value| value.parse().ok())
                        .expect("bundled tab icon must use integer x, y, width and height")
                })
            })
            .collect()
    })
});

fn tab_icon(tab: Tab) -> &'static [[u8; 4]] {
    let index = match tab {
        Tab::Tasks => 0,
        Tab::Participants => 1,
        Tab::Inbox => 2,
        Tab::Activity => 3,
    };
    &TAB_ICONS[index]
}

impl TextRenderer {
    pub(super) fn build_agent_board_items(
        &mut self,
        state: &AppState,
        layout: &WorkspaceLayout,
        theme: &Theme,
    ) {
        let scale = self.scale_factor;
        if let Some(header) = layout.workspace_header
            && let Some(workspace) = state.active_workspace()
        {
            let button = header_button(header, scale, layout.agent_board.is_some());
            let command = layout.command_palette_button(scale);
            let left = command.map_or(button.rect.x, |rect| rect.x);
            let subtitle = workspace
                .git_branch
                .as_deref()
                .or(state.remote_host.as_deref());
            let title_rect = Rect::new(
                header.x,
                header.y + if subtitle.is_some() { 1. * scale } else { 0. },
                (left - header.x - 6. * scale).max(0.),
                if subtitle.is_some() {
                    header.height * 0.58
                } else {
                    header.height
                },
            );
            let title = Item {
                rect: title_rect,
                label: workspace.name.clone(),
                appearance: Appearance::Section,
                action: None,
            };
            self.board_label(&title, state, theme);
            if let Some(subtitle) = subtitle {
                self.board_label(
                    &Item {
                        rect: Rect::new(
                            title_rect.x,
                            title_rect.bottom() - 2. * scale,
                            title_rect.width,
                            header.height * 0.40,
                        ),
                        label: subtitle.into(),
                        appearance: Appearance::Muted,
                        action: None,
                    },
                    state,
                    theme,
                );
            }
            if let Some(command) = command {
                self.push_chrome_button(ChromeLineSpec {
                    text: if command.width >= 101. * scale {
                        if cfg!(target_os = "macos") {
                            "Commands ⌘K"
                        } else {
                            "Commands ^K"
                        }
                    } else {
                        "Commands"
                    },
                    left: command.x + 5. * scale,
                    top: command.y + (command.height - 16. * scale) / 2.,
                    max_w: (command.width - 10. * scale).max(0.),
                    bounds: command,
                    font_size_logical: 11.,
                    line_height_logical: 16.,
                    color: theme.text_primary,
                    bold: false,
                });
            }
            self.board_label(&button, state, theme);
        }
        if let Some(board) = &layout.agent_board {
            for item in &board.items {
                self.board_label(item, state, theme);
            }
        }
    }

    fn board_label(&mut self, item: &Item, state: &AppState, theme: &Theme) {
        let s = self.scale_factor;
        let approval = approval_style(item, state, s);
        let rect = approval.as_ref().map_or(item.rect, |style| style.rect);
        let (font, fg, bold) = match item.appearance {
            Appearance::Title => (18., theme.text_primary, false),
            Appearance::Section => (14., theme.text_primary, false),
            Appearance::Muted => (12., theme.text_muted, false),
            Appearance::Primary | Appearance::Selected => (13., theme.border_focused, true),
            Appearance::Approval if approval.is_some_and(|style| style.hovered) => {
                (13., theme.border_focused, false)
            }
            _ => (13., theme.text_primary, false),
        };
        let line = font * 1.35;
        let padding = 9. * s;
        let spec = ChromeLineSpec {
            text: &item.label,
            left: rect.x + padding,
            top: rect.y + ((rect.height - line * s) / 2.).max(0.),
            max_w: (rect.width - padding * 2.).max(1.),
            bounds: rect,
            font_size_logical: font,
            line_height_logical: line,
            color: fg,
            bold,
        };
        match item.action {
            Some(Action::Tab(tab)) => self.board_tab_label(spec, tab, theme),
            Some(_) => self.push_chrome_button(spec),
            None => self.push_chrome_line(spec),
        }
    }

    fn board_tab_label(&mut self, spec: ChromeLineSpec<'_>, tab: Tab, theme: &Theme) {
        let scale = self.scale_factor;
        let icon_size = TAB_ICON_SIZE * scale;
        let icon_span = (TAB_ICON_SIZE + TAB_ICON_GAP) * scale;
        // Shape without clipping to measure the full label before reserving icon space.
        let full_spec = ChromeLineSpec {
            max_w: spec.max_w.max(128. * scale),
            ..spec
        };
        let Some(mut item) = self.build_chrome_item(full_spec, true) else {
            return;
        };
        let label_width = item
            .buffer
            .layout_runs()
            .next()
            .map_or(0., |run| run.line_w);
        if label_width <= 0.
            || label_width + icon_span > spec.max_w
            || icon_size > spec.bounds.height
        {
            self.push_chrome_button(spec);
            return;
        }

        let icon_x = (spec.bounds.x + (spec.bounds.width - label_width - icon_span) / 2.).round();
        let icon_y = (spec.bounds.y + (spec.bounds.height - icon_size) / 2.).round();
        self.board_icon_quads
            .extend(tab_icon(tab).iter().map(|&[x, y, width, height]| {
                QuadInstance::from_xywh(
                    icon_x + f32::from(x) * scale,
                    icon_y + f32::from(y) * scale,
                    f32::from(width) * scale,
                    f32::from(height) * scale,
                    theme.text_muted,
                )
            }));
        item.left = (icon_x + icon_span).round();
        self.chrome_items.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_board_tab_centers_muted_glyph_with_label_and_hides_it_when_space_is_tight() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            500,
            100,
            1.,
            14.,
            None,
        );
        let theme = Theme::dark();
        let state = AppState::new();
        let mut tab = Item {
            rect: Rect::new(0., 0., 200., 29.),
            label: "Participants".into(),
            appearance: Appearance::Selected,
            action: Some(Action::Tab(Tab::Participants)),
        };

        renderer.board_label(&tab, &state, &theme);
        let label = &renderer.chrome_items[0];
        let width = label.buffer.layout_runs().next().unwrap().line_w;
        assert_eq!(label.default_color, theme.border_focused.to_glyphon_color());
        assert_eq!(renderer.board_icon_quads.len(), 6);
        for quad in &renderer.board_icon_quads {
            assert_eq!(quad.color, theme.text_muted.to_array());
        }
        let [first_x, _, first_width, first_height] = renderer.board_icon_quads[0].rect;
        assert_eq!((first_width, first_height), (3., 3.));
        let icon_left = first_x - 3.;
        assert!(((icon_left + label.left + width) / 2. - tab.rect.width / 2.).abs() <= 1.);

        renderer.board_icon_quads.clear();
        tab.rect.width = (width + 20.).ceil();
        renderer.board_label(&tab, &state, &theme);
        let label = &renderer.chrome_items[1];
        assert!((label.left - (tab.rect.width - width) / 2.).abs() <= 1.);
        assert!(renderer.board_icon_quads.is_empty());
    }
}
