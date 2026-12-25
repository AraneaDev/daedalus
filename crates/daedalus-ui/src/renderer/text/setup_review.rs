use super::{
    AppState, ChromeLineSpec, ChromeText, Rect, TextRenderer, Theme, rect_to_bounds,
    truncate_right_with_ellipsis,
};
use crate::layout::overlays::modal_choice_box;
use crate::renderer::workbench_icons::WorkbenchIcon;
use crate::setup_review::{Control, modal_rect, role_label};
use daedalus_proto::PaneRole;
use unicode_width::UnicodeWidthStr;

impl TextRenderer {
    pub(super) fn build_setup_review_items(
        &mut self,
        state: &AppState,
        theme: &Theme,
        w: f32,
        h: f32,
    ) {
        let review = &state.setup_review;
        let dpi = self.scale_factor;
        let modal = modal_rect(w, h, dpi);
        let layout = review.layout(modal, dpi);
        let scale = layout.body_unit;
        let glyph = self.cell_w / (self.font_size_logical * dpi);
        self.push_dialog_title(
            "Review setup",
            WorkbenchIcon::Clipboard,
            layout.header,
            theme.text_primary,
            0.,
        );
        let mut line = |text: &str, rect: Rect, clip: Rect, size: f32, color, bold, centered| {
            let Some(visible) = rect.intersection(clip) else {
                return;
            };
            let inset = 6. * scale;
            let max_w = (rect.width - 2. * inset).max(1.);
            let columns = (max_w / (glyph * size * scale)) as usize;
            let label = truncate_right_with_ellipsis(text, columns);
            let spec = ChromeLineSpec {
                text: &label,
                bounds: rect,
                left: rect.x + inset,
                top: rect.y + (rect.height - size * 1.4 * scale) / 2.,
                max_w,
                font_size_logical: size * scale / dpi,
                line_height_logical: size * 1.4 * scale / dpi,
                color,
                bold,
            };
            if let Some(mut item) = self.build_chrome_text(spec, ChromeText::line(centered)) {
                item.clip_to(rect_to_bounds(visible));
                self.modal_items.push(item);
            }
        };
        line(
            &format!(
                "Daemon host {} · {} · {}",
                review.host(),
                review.name,
                review.folder.display()
            ),
            layout.context,
            modal,
            super::CHROME_SUB_FONT_SIZE_LOGICAL,
            theme.text_muted,
            false,
            false,
        );
        for i in 0..3 {
            let status = review.status(i);
            let (role_bounds, status_bounds) = layout.summary_labels(i);
            line(
                role_label(PaneRole::ALL[i]),
                role_bounds,
                layout.body,
                14.,
                theme.text_primary,
                false,
                false,
            );
            let attention = matches!(status, "Missing" | "Needs check" | "Incomplete command");
            line(
                status,
                status_bounds,
                layout.body,
                12.,
                if attention {
                    theme.status_busy
                } else {
                    theme.text_muted
                },
                attention,
                false,
            );
            if review.details_expanded {
                line(
                    role_label(PaneRole::ALL[i]),
                    layout.command_heading(i),
                    layout.body,
                    12.,
                    theme.text_muted,
                    false,
                    false,
                );
            }
        }
        let mut actions = Vec::new();
        let mut checks = Vec::new();
        for &(control, rect) in &layout.controls {
            let Some(visible) = layout.visible_control(control, rect) else {
                continue;
            };
            let active = review.focus == control;
            if let Control::Launch(index) = control {
                let square = modal_choice_box(rect, scale);
                let label = Rect::new(
                    square.right(),
                    rect.y,
                    (rect.right() - square.right()).max(0.),
                    rect.height,
                );
                let color = if review.enabled(control) {
                    theme.text_primary
                } else {
                    theme.text_muted
                };
                line(
                    "Start",
                    label,
                    visible,
                    super::CHROME_FONT_SIZE_LOGICAL,
                    color,
                    false,
                    false,
                );
                if review.starts_on_open(index)
                    && square.y >= visible.y
                    && square.bottom() <= visible.bottom()
                    && square.right() <= visible.right()
                {
                    checks.push(square);
                }
                continue;
            }
            if control == Control::Tool && !review.busy && !review.enabled(control) {
                let tool = review.label(control);
                let text = if layout.compact {
                    tool
                } else {
                    format!("Missing tool · {tool}")
                };
                line(
                    &text,
                    rect,
                    visible,
                    super::CHROME_FONT_SIZE_LOGICAL,
                    theme.text_primary,
                    true,
                    false,
                );
                continue;
            }
            let text = match control {
                Control::Command(i) if active => {
                    let max = ((rect.width - 12. * scale)
                        / (glyph * super::CHROME_FONT_SIZE_LOGICAL * scale))
                        as usize;
                    let value = review.command(i);
                    let before = super::truncate_left_with_ellipsis(
                        &value[..review.caret()],
                        max.saturating_sub(1),
                    );
                    let after = truncate_right_with_ellipsis(
                        &value[review.caret()..],
                        max.saturating_sub(before.width() + 1),
                    );
                    format!("{before}│{after}")
                }
                Control::Command(i) if review.command(i).is_empty() => "Add command…".into(),
                Control::Open => review.open_label(layout.compact),
                Control::Agent if layout.compact => "Agent".into(),
                Control::Install if layout.compact => "Install".into(),
                Control::Guide if layout.compact => "Guide".into(),
                _ => control
                    .footer_caption(layout.compact)
                    .map_or_else(|| review.label(control), str::to_owned),
            };
            let color = if !review.enabled(control) {
                theme.text_muted
            } else if control == Control::Open {
                theme.border_focused
            } else {
                theme.text_primary
            };
            let icon = match control {
                Control::Open => None,
                Control::Details => Some(if review.details_expanded {
                    WorkbenchIcon::ChevronDown
                } else {
                    WorkbenchIcon::ChevronRight
                }),
                Control::Agent => Some(WorkbenchIcon::Refresh),
                Control::Tool => Some(WorkbenchIcon::ChevronRight),
                Control::Back => Some(WorkbenchIcon::ChevronLeft),
                Control::Check => Some(WorkbenchIcon::Search),
                Control::Install | Control::Guide | Control::Dependencies => {
                    Some(WorkbenchIcon::Launch)
                }
                Control::Cancel => Some(WorkbenchIcon::Close),
                _ => None,
            };
            if let Some(icon) = icon
                && visible == rect
            {
                let unit = if control.in_body() {
                    scale
                } else {
                    layout.unit
                };
                actions.push((text, rect, icon, color, unit));
                continue;
            }
            line(
                &text,
                rect,
                visible,
                super::CHROME_FONT_SIZE_LOGICAL,
                color,
                false,
                !matches!(control, Control::Command(_) | Control::Dependencies),
            );
        }
        line(
            &review.detail(),
            layout.tool_detail(),
            layout.body,
            12.,
            theme.text_muted,
            false,
            false,
        );
        line(
            &review.feedback,
            layout.feedback,
            modal,
            12.,
            theme.status_busy,
            false,
            false,
        );
        for rect in checks {
            self.modal_icon(WorkbenchIcon::Check, rect, 12. * scale, theme.bg_pane);
        }
        for (text, rect, icon, color, unit) in actions {
            self.modal_icon_button(&text, rect, icon, unit, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::tests::make_state_with_agent_row;
    use crate::setup_review::SetupAction;
    use daedalus_proto::{PaneRole, SetupInspection};

    #[test]
    fn compact_setup_review_keeps_disclosure_and_actions_legible() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            320,
            420,
            1.,
            14.,
            None,
        );
        let (mut state, layout) = make_state_with_agent_row();
        state.setup_review.begin(
            "Orbit".into(),
            "/repo".into(),
            SetupInspection {
                host: "dev".into(),
                platform: "linux".into(),
                install_commands: None,
                guides: None,
                commands: vec![(PaneRole::Agent, vec!["codex".into()])],
                available: vec!["codex".into()],
                dependency_install: None,
            },
        );
        renderer.prepare(&device, &queue, &state, &layout, &Theme::dark(), 320., 420.);
        assert!(
            renderer
                .modal_items
                .iter()
                .any(|item| item.buffer.lines[0].text() == "Development server")
        );
        assert_eq!(
            renderer
                .modal_items
                .iter()
                .filter(|item| item.buffer.lines[0].text() == "Start")
                .count(),
            3
        );
        assert_eq!(
            renderer
                .modal_glyphs
                .iter()
                .filter(|glyph| glyph.id == WorkbenchIcon::Check as u16)
                .count(),
            1
        );
        for (caption, icon) in [
            ("Command details", WorkbenchIcon::ChevronRight),
            ("Back", WorkbenchIcon::ChevronLeft),
            ("Cancel", WorkbenchIcon::Close),
            ("Check", WorkbenchIcon::Search),
        ] {
            let text = renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == caption)
                .unwrap();
            assert!(
                renderer.modal_glyphs.iter().any(|glyph| {
                    glyph.id == icon as u16
                        && glyph.top >= text.bounds.top as f32
                        && glyph.top < text.bounds.bottom as f32
                }),
                "expected icon with {caption}"
            );
        }
        assert!(
            renderer
                .modal_items
                .iter()
                .any(|item| item.buffer.lines[0].text() == "Start 1 terminal")
        );
    }

    #[test]
    fn wide_review_names_every_footer_action() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let (mut state, layout) = make_state_with_agent_row();
        state.setup_review.begin(
            "Orbit".into(),
            "/repo".into(),
            SetupInspection {
                host: "dev".into(),
                platform: "linux".into(),
                install_commands: None,
                guides: None,
                commands: vec![(PaneRole::Agent, vec!["codex".into()])],
                available: vec!["codex".into()],
                dependency_install: None,
            },
        );
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1200,
            800,
            1.,
            14.,
            None,
        );
        renderer.prepare(
            &device,
            &queue,
            &state,
            &layout,
            &Theme::dark(),
            1200.,
            800.,
        );
        for caption in [
            "Back",
            "Cancel",
            "Check executables",
            "Open and start 1 terminal",
        ] {
            assert!(
                renderer
                    .modal_items
                    .iter()
                    .any(|item| item.buffer.lines[0].text() == caption),
                "missing {caption}"
            );
        }
    }

    #[test]
    fn windows_review_displays_launch_arguments_and_routes_clicks_at_rendered_bounds() {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let mut renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1200,
            800,
            1.,
            14.,
            None,
        );
        let (mut state, layout) = make_state_with_agent_row();
        let executable = r"C:\Dev Tools\agent.exe";
        let argv = vec![executable.into(), r"C:\My Work\".into()];
        state.setup_review.begin(
            "Orbit".into(),
            r"C:\My Work".into(),
            SetupInspection {
                host: "win-dev".into(),
                platform: "windows".into(),
                install_commands: None,
                guides: None,
                commands: vec![(PaneRole::Agent, argv.clone())],
                available: vec![executable.into()],
                dependency_install: None,
            },
        );
        state.setup_review.activate(Control::Details);
        let frame = |renderer: &mut TextRenderer, state: &mut AppState| {
            renderer.prepare(&device, &queue, state, &layout, &Theme::dark(), 1200., 800.);
        };
        frame(&mut renderer, &mut state);
        let line = |text| {
            renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == text)
                .unwrap()
        };
        line(r#""C:\Dev Tools\agent.exe" "C:\My Work\\""#);
        assert_eq!(
            state.setup_review.commands().unwrap(),
            [(PaneRole::Agent, argv, true)]
        );

        let click = |state: &mut AppState, label| {
            let b = line(label).bounds;
            state.setup_review.click(
                (b.left + b.right) as f32 / 2.,
                (b.top + b.bottom) as f32 / 2.,
                1200.,
                800.,
                1.,
            )
        };
        assert_eq!(
            click(&mut state, "Open and start 1 terminal"),
            SetupAction::Open
        );
        assert_eq!(click(&mut state, "Back"), SetupAction::Back);
        state.setup_review.open = false;
        state
            .workspace_form
            .revisit(&state.setup_review.folder, &state.setup_review.name, true);
        frame(&mut renderer, &mut state);
        let labels: Vec<_> = renderer
            .modal_items
            .iter()
            .map(|item| item.buffer.lines[0].text())
            .collect();
        assert!(labels.contains(&"New workspace"));
        assert!(labels.iter().any(|text| text.contains(r"C:\My Work")));
        assert!(!labels.contains(&"Open and start 1 terminal"));
        assert!(state.workspace_form.name_is_fixed());
    }
}
