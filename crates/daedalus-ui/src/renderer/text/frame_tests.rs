use super::*;
use crate::renderer::tests::make_state_with_agent_row;
use crate::settings::Control;
use crate::state::{AgentPreset, ConnectionState, SearchState};
use daedalus_proto::PaneRole;
use daedalus_proto::actions::DefaultAgent;

struct Frame {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: TextRenderer,
    state: AppState,
    layout: WorkspaceLayout,
}

impl Frame {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&Default::default());
        let renderer = TextRenderer::new(
            &device,
            &queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            1200,
            800,
            1.,
            14.,
            None,
        );
        let (state, layout) = make_state_with_agent_row();
        Self {
            device,
            queue,
            renderer,
            state,
            layout,
        }
    }

    fn widget_editor() -> Self {
        use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

        let mut frame = Self::new();
        let settings = &mut frame.state.settings;
        settings.begin(vec![]);
        settings.custom_supported = true;
        settings.widget_workspace = frame.state.active_workspace_id;
        settings.custom.accept_snapshot(WorkbenchState {
            revision: 1,
            document: WorkspaceDocument::new("Orbit".into()),
            repo_baseline: None,
        });
        settings.open_custom_page();
        settings.activate(Control::CustomNew);
        frame
    }

    fn labels(&mut self, w: f32, h: f32) -> Vec<String> {
        self.renderer.prepare(
            &self.device,
            &self.queue,
            &self.state,
            &self.layout,
            &Theme::dark(),
            w,
            h,
        );
        self.renderer
            .modal_items
            .iter()
            .map(|item| item.buffer.lines[0].text().to_owned())
            .collect()
    }
}

#[test]
fn release_notes_once_tracks_only_frames_with_scrollable_notes() {
    let mut frame = Frame::new();
    frame.state.release_notes = Some(crate::state::ReleaseNotes {
        session: uuid::Uuid::new_v4(),
        title: "What changed in Daedalus 1.0.0".into(),
        text: "Offline release notes\n".repeat(40),
        scroll: 0,
        scroll_limit: 0,
    });
    let labels = frame.labels(1200., 800.);
    assert!(labels.iter().any(|label| label == "Offline release notes"));
    assert!(labels.iter().any(|label| label == "Close"));
    assert!(frame.renderer.release_notes_limit.is_some_and(|n| n > 0));
    frame.state.release_notes = None;
    frame.labels(1200., 800.);
    assert_eq!(frame.renderer.release_notes_limit, None);
}

#[test]
fn short_terminal_close_keeps_failure_visible_with_a_long_session_name() {
    let mut frame = Frame::new();
    let id = frame.state.focused_pane_id().unwrap();
    frame.state.panes.get_mut(&id).unwrap().summary.session_name =
        Some("Repository synchronization and verification terminal ".repeat(12));
    let modal = &mut frame.state.terminal_close_modal;
    modal.open(id);
    modal.start_submission();
    modal.fail_submission(id, modal.session(), "Could not stop terminal.".into());

    let labels = frame.labels(320., 192.);
    assert!(
        labels
            .iter()
            .any(|label| label == "Could not stop terminal.")
    );
    assert!(labels.iter().any(|label| label == "Close terminal"));
}

#[test]
fn stop_workspace_confirmation_names_the_workspace_and_keeps_failures_visible() {
    let mut frame = Frame::new();
    frame.state.connection = ConnectionState::Connected;
    let workspace = frame.state.active_workspace_id.unwrap();
    frame.state.stop_workspace_modal.open(workspace);
    let title = frame.state.stopping_workspace_title().unwrap();
    let notice = frame.state.stopping_workspace_notice().unwrap();

    let labels = frame.labels(1200., 800.);
    for expected in [title.as_str(), notice.as_str(), "Cancel", "Stop workspace"] {
        assert!(
            labels.iter().any(|label| label == expected),
            "{expected:?} missing from {labels:?}"
        );
    }

    let modal = &mut frame.state.stop_workspace_modal;
    modal.start_submission();
    let labels = frame.labels(1200., 800.);
    assert!(labels.iter().any(|label| label == "Stopping workspace…"));

    let modal = &mut frame.state.stop_workspace_modal;
    modal.fail_submission(workspace, modal.session(), "Compose stop failed.".into());
    let labels = frame.labels(320., 192.);
    assert!(labels.iter().any(|label| label == "Compose stop failed."));
    assert!(labels.iter().any(|label| label == "Stop workspace"));
}

#[test]
fn diagnostics_render_compact_actions_and_name_the_focused_action() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.activate(Control::DiagnosticsPage);
    let initial = frame.labels(1000., 620.);
    assert!(
        !initial
            .iter()
            .any(|label| label == "Refresh diagnostics" || label == "Copy diagnostics")
    );
    let dialog = &frame.state.settings;
    let layout = dialog.layout(dialog.modal_rect(1000., 620., 1.), 1.);
    for (control, icon) in [
        (Control::DiagnosticRefresh, WorkbenchIcon::Refresh),
        (Control::DiagnosticCopy, WorkbenchIcon::Copy),
    ] {
        let rect = layout
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1;
        assert_eq!(rect.height, crate::layout::BUTTON_HEIGHT * layout.unit);
        assert!(rect.width >= rect.height);
        assert!(
            frame
                .renderer
                .modal_glyphs
                .iter()
                .any(|glyph| { glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top) })
        );
    }
    frame.state.settings.set_focus(Control::DiagnosticRefresh);
    assert!(
        frame
            .labels(1000., 620.)
            .iter()
            .any(|label| label == "Refresh diagnostics")
    );
}

#[test]
fn dialog_titles_and_actions_share_their_type_scale() {
    let mut frame = Frame::new();
    let sizes = |frame: &mut Frame, title: &str, action: &str| {
        frame.labels(1000.0, 570.0);
        [title, action].map(|label| {
            frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == label)
                .expect("visible control")
                .buffer
                .metrics()
                .font_size
        })
    };
    frame.state.settings.begin(vec![]);
    let settings = sizes(&mut frame, "Workspace settings", "Cancel");
    frame.state.settings.open = false;
    frame.state.worktree_modal.open();
    let worktree = sizes(&mut frame, "New Git Worktree", "Cancel");
    assert_eq!(settings, worktree);
    assert!(settings[0] > settings[1]);
}

#[test]
fn desktop_modal_titles_share_the_left_inset_and_center_of_the_header() {
    use crate::layout::overlays::{worktree_content_scale, worktree_modal_rect};
    use crate::layout::picker::choice_picker_layout;
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    let (width, height) = (1000., 700.);
    let assert_title = |frame: &mut Frame,
                        label: &str,
                        icon: WorkbenchIcon,
                        modal: Rect,
                        header_height: f32,
                        unit: f32| {
        frame.labels(width, height);
        let title = frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == label)
            .expect("visible title");
        let glyph = frame
            .renderer
            .modal_glyphs
            .iter()
            .find(|glyph| glyph.id == icon as u16)
            .expect("visible title icon");
        let expected_left = modal.x + 13. * unit;
        // The visible title band starts inside the outer border.
        let expected_middle = modal.y + (header_height + 1.) / 2.;
        assert!(
            (glyph.left - expected_left).abs() <= 0.5,
            "{label} icon inset"
        );
        assert!(
            (glyph.top + glyph.height / 2. - expected_middle).abs() <= 0.5,
            "{label} icon center"
        );
        let middle = title.top + title.buffer.metrics().line_height / 2.;
        assert!(
            (middle - expected_middle).abs() <= 0.5,
            "{label} title center"
        );
        assert!(
            (title.left - glyph.left - glyph.width - 7. * unit).abs() <= 0.5,
            "{label} icon gap"
        );
    };

    frame.state.settings.begin(vec![]);
    let modal = frame.state.settings.modal_rect(width, height, 1.);
    let layout = frame.state.settings.layout(modal, 1.);
    assert_title(
        &mut frame,
        "Workspace settings",
        WorkbenchIcon::Settings,
        modal,
        layout.title.height,
        layout.unit,
    );
    frame.state.settings.open = false;

    frame
        .state
        .workspace_form
        .begin(std::path::Path::new("/repo"));
    let form = &frame.state.workspace_form;
    let modal = form.modal_rect(width, height, 1.);
    assert_title(
        &mut frame,
        "New workspace",
        WorkbenchIcon::Folder,
        modal,
        38.,
        1.,
    );
    frame.state.workspace_form.open = false;

    frame.state.setup_review.begin(
        "Demo".into(),
        "/repo".into(),
        daedalus_proto::SetupInspection {
            commands: vec![],
            available: vec!["sh".into()],
            host: "local".into(),
            platform: "linux".into(),
            install_commands: None,
            guides: None,
            dependency_install: None,
        },
    );
    let modal = crate::setup_review::modal_rect(width, height, 1.);
    assert_title(
        &mut frame,
        "Review setup",
        WorkbenchIcon::Clipboard,
        modal,
        38.,
        1.,
    );
    frame.state.setup_review.open = false;

    frame.state.worktree_modal.open();
    let modal = worktree_modal_rect(width, height, 1.);
    let unit = worktree_content_scale(modal, 1.);
    assert_title(
        &mut frame,
        "New Git Worktree",
        WorkbenchIcon::Branch,
        modal,
        38. * unit,
        unit,
    );

    frame.state.worktree_modal.open = false;

    frame
        .state
        .terminal_close_modal
        .open(frame.state.focused_pane_id().unwrap());
    let (modal, _) = crate::layout::overlays::confirmation_rects(width, height, 1.);
    assert_title(
        &mut frame,
        "Close terminal?",
        WorkbenchIcon::Close,
        modal,
        38.,
        1.,
    );
    frame.state.terminal_close_modal = Default::default();

    frame.state.picker.open_with(AgentPreset::ALL[0]);
    let picker = choice_picker_layout(
        width,
        height,
        1.,
        crate::agent_preset::AgentPreset::ALL.len(),
        0,
        false,
    );
    assert_title(
        &mut frame,
        "Add agent",
        WorkbenchIcon::Launch,
        picker.modal,
        38. * picker.unit,
        picker.unit,
    );

    frame.state.picker.close();
    frame.state.action_palette.open();
    frame.state.action_palette.global = true;
    frame.state.action_palette.commands = frame.state.global_palette_commands();
    let picker =
        crate::layout::picker::action_palette_choices_layout(width, height, 1., &frame.state);
    assert_title(
        &mut frame,
        "Command palette",
        WorkbenchIcon::CommandSearch,
        picker.modal,
        32. * picker.unit,
        picker.unit,
    );
}

#[test]
fn command_palette_paints_group_shortcut_and_destructive_icon_inside_their_rows() {
    use crate::layout::picker::action_palette_choices_layout;
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use crate::state::GlobalCommand;

    let mut frame = Frame::new();
    frame.state.action_palette.open();
    frame.state.action_palette.global = true;
    frame
        .state
        .action_palette
        .set_query("close terminal".into());
    frame.state.action_palette.commands = frame.state.global_palette_commands();
    let (width, height) = (400., 510.);
    let labels = frame.labels(width, height);
    let hint = GlobalCommand::CloseTerminal
        .shortcut(cfg!(target_os = "macos"), false)
        .unwrap();
    let index_of = |label| labels.iter().position(|text| text == label).unwrap();
    assert!(index_of("Terminal") < index_of("Close terminal"));
    let layout = action_palette_choices_layout(width, height, 1., &frame.state);
    let row = layout.choice_rect(0).expect("visible close row");
    let hint_item = &frame.renderer.modal_items[index_of(hint)];
    assert!(row.contains(hint_item.left, hint_item.top));
    assert!(frame.renderer.modal_glyphs.iter().any(|icon| {
        icon.id == WorkbenchIcon::Warning as u16 && row.contains(icon.left, icon.top)
    }));
}

#[test]
fn short_picker_titles_keep_the_standard_icon_gap_and_align_with_close() {
    use crate::layout::picker::action_palette_choices_layout;
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    let (width, height, dpi) = (480., 134., 1.5);
    frame
        .renderer
        .resize(&frame.queue, width as u32, height as u32, dpi);
    frame.state.action_palette.open();
    frame.state.action_palette.global = true;
    frame.state.action_palette.commands = frame.state.global_palette_commands();
    let picker = action_palette_choices_layout(width, height, dpi, &frame.state);
    assert!(picker.unit < dpi);

    frame.labels(width, height);
    let header = picker.title();
    let close = picker.close();
    let title = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Command palette")
        .expect("visible heading");
    let icon = |icon: WorkbenchIcon| {
        frame
            .renderer
            .modal_glyphs
            .iter()
            .find(|glyph| glyph.id == icon as u16)
            .expect("visible header icon")
    };
    let heading_icon = icon(WorkbenchIcon::CommandSearch);
    let close_icon = icon(WorkbenchIcon::Close);
    let center = header.y + (header.height + dpi.round()) / 2.;
    let inset = 12. * dpi + dpi.round();

    assert_eq!(title.buffer.metrics().font_size, 14. * dpi);
    assert_eq!(heading_icon.width, (14. * dpi).round());
    assert_eq!(close_icon.width, heading_icon.width);
    assert_eq!(heading_icon.left, (header.x + inset).round());
    assert_eq!(close.right(), (header.right() - inset).round());
    assert_eq!(
        title.left,
        heading_icon.left + heading_icon.width + (7. * dpi).round()
    );
    for glyph in [heading_icon, close_icon] {
        assert!((glyph.top + glyph.height / 2. - center).abs() <= 0.5);
    }
    assert!((title.top + title.buffer.metrics().line_height / 2. - center).abs() <= 0.5);
    assert_eq!(
        title.top + title.buffer.metrics().line_height / 2.,
        heading_icon.top.round() + heading_icon.height / 2.
    );
    assert!(close.bottom() <= picker.query().y);
}

#[test]
fn compact_settings_and_setup_keep_title_and_icons_at_browser_header_metrics() {
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    let (width, height) = (320., 420.);
    let assert_header =
        |frame: &mut Frame, text: &str, icon: WorkbenchIcon, modal: Rect, height: f32| {
            let title = frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == text)
                .expect("visible heading");
            let glyph = frame
                .renderer
                .modal_glyphs
                .iter()
                .find(|glyph| glyph.id == icon as u16)
                .expect("visible heading icon");
            let center = modal.y + (height + 1.) / 2.;
            assert!((title.top + title.buffer.metrics().line_height / 2. - center).abs() <= 0.5);
            assert!((glyph.top + glyph.height / 2. - center).abs() <= 0.5);
            assert_eq!(glyph.left, modal.x + 13.);
            assert_eq!(glyph.width, 14.);
            assert_eq!(title.left, glyph.left + glyph.width + 7.);
        };

    frame.state.settings.begin(vec![]);
    let modal = frame.state.settings.modal_rect(width, height, 1.);
    frame.labels(width, height);
    assert_header(
        &mut frame,
        "Workspace settings",
        WorkbenchIcon::Settings,
        modal,
        54.,
    );
    let close = frame
        .renderer
        .modal_glyphs
        .iter()
        .find(|glyph| glyph.id == WorkbenchIcon::Close as u16 && glyph.top < modal.y + 54.)
        .expect("visible header close icon");
    assert_eq!(close.width, 14.);
    assert!((close.top + close.height / 2. - modal.y - 27.5).abs() <= 0.5);

    frame.state.settings.open = false;
    frame.state.setup_review.begin(
        "Demo".into(),
        "/repo".into(),
        daedalus_proto::SetupInspection {
            commands: vec![],
            available: vec!["sh".into()],
            host: "local".into(),
            platform: "linux".into(),
            install_commands: None,
            guides: None,
            dependency_install: None,
        },
    );
    let modal = crate::setup_review::modal_rect(width, height, 1.);
    assert_eq!((modal.x, modal.y), (12., 12.));
    frame.labels(width, height);
    assert_header(
        &mut frame,
        "Review setup",
        WorkbenchIcon::Clipboard,
        modal,
        38.,
    );
    let context = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text().starts_with("Daemon host local"))
        .expect("visible setup context");
    assert!(context.top >= modal.y + 38.);
}

#[test]
fn compact_workspace_dialog_keeps_the_standard_title_inset_and_size() {
    use crate::renderer::workbench_icons::WorkbenchIcon;

    for dpi in [1., 1.25] {
        let mut frame = Frame::new();
        let (width, height) = (320. * dpi, 640. * dpi);
        frame
            .renderer
            .resize(&frame.queue, width as u32, height as u32, dpi);
        frame
            .state
            .workspace_form
            .begin(std::path::Path::new("/repo"));
        let form = &frame.state.workspace_form;
        let header = form.title_rect(form.modal_rect(width, height, dpi));
        frame.labels(width, height);
        let glyph = frame
            .renderer
            .modal_glyphs
            .iter()
            .find(|glyph| glyph.id == WorkbenchIcon::Folder as u16)
            .expect("visible title icon");
        let title = frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == "New workspace")
            .expect("visible title");
        let metrics = title.buffer.metrics();
        let border = dpi.round();
        let center = header.y + (header.height + border) / 2.;
        assert_eq!(glyph.left, (header.x + border + 12. * dpi).round());
        assert_eq!(glyph.width, (14. * dpi).round());
        assert!((glyph.top + glyph.height / 2. - center).abs() <= 0.5);
        let icon_center = glyph.top + glyph.height / 2.;
        assert!((title.top + metrics.line_height / 2. - icon_center).abs() < 0.01);
        assert_eq!(metrics.font_size, 14. * dpi);
        assert_eq!(title.left, glyph.left + (21. * dpi).round());
    }
}

#[test]
fn short_worktree_keeps_the_standard_header_above_its_controls() {
    use crate::layout::overlays::{WorktreeListLayout, worktree_button_rects, worktree_input_rect};
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    let (width, height, dpi) = (400., 225., 1.25);
    frame
        .renderer
        .resize(&frame.queue, width as u32, height as u32, dpi);
    frame.state.worktree_modal.open();

    let (modal, list) = WorktreeListLayout::for_view(width, height, dpi, 1, 0);
    let input = worktree_input_rect(modal, dpi);
    let (cancel, _) = worktree_button_rects(modal, dpi);
    frame.labels(width, height);

    let title = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "New Git Worktree")
        .expect("visible heading");
    let icon = frame
        .renderer
        .modal_glyphs
        .iter()
        .find(|glyph| glyph.id == WorkbenchIcon::Branch as u16)
        .expect("visible heading icon");
    let header_bottom = modal.y + 38. * dpi;
    let center = (modal.y + dpi.round() + header_bottom) / 2.;
    assert!((icon.top + icon.height / 2. - center).abs() <= 0.5);
    assert!((title.top + title.buffer.metrics().line_height / 2. - center).abs() <= 0.5);
    assert_eq!(icon.left, (modal.x + 12. * dpi + dpi.round()).round());
    assert!(input.y >= header_bottom);
    assert!(input.bottom() < list.panel.y);
    assert!(list.panel.bottom() < cancel.y);
}

#[test]
fn compact_template_library_keeps_visible_action_captions_and_icons() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use daedalus_proto::workbench::{WidgetLibrary, WidgetTemplate};

    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.custom_supported = true;
    settings.activate(Control::TemplatesPage);
    settings.receive_template_library(WidgetLibrary {
        revision: 1,
        templates: vec![WidgetTemplate {
            id: "git-worktree".into(),
            name: "Git Worktree".into(),
            definition: Default::default(),
        }],
    });

    for width in [320., 360., 400., 816.] {
        frame.labels(width, 640.);
        let settings = &frame.state.settings;
        let modal = settings.modal_rect(width, 640., 1.);
        let layout = settings.layout(modal, 1.);
        for (control, complete, compact, icon) in [
            (
                Control::ReviewLibraryTemplate,
                "Review template file",
                "Review file",
                WorkbenchIcon::Folder,
            ),
            (
                Control::ExportLibraryTemplate,
                "Export template TOML",
                "Export TOML",
                WorkbenchIcon::Sharing,
            ),
            (
                Control::RemoveLibraryTemplate,
                "Remove template",
                "Remove",
                WorkbenchIcon::Close,
            ),
        ] {
            let caption = if width < 500. { compact } else { complete };
            let rect = layout
                .controls
                .iter()
                .find(|(candidate, _)| *candidate == control)
                .unwrap()
                .1;
            assert_eq!(rect.height, 29.);
            assert_eq!(settings.label(control), complete);
            let item = frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == caption)
                .unwrap_or_else(|| panic!("expected {caption} at {width}px"));
            let run = item.buffer.layout_runs().next().unwrap();
            assert!(run.glyphs.iter().all(|glyph| glyph.start < glyph.end));
            assert_eq!(run.glyphs.last().unwrap().end, caption.len());
            assert!(item.left + run.line_w <= rect.right());
            let glyph = frame
                .renderer
                .modal_glyphs
                .iter()
                .find(|glyph| glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top))
                .expect("visible icon in the same button");
            assert!(glyph.left + glyph.width < item.left);
        }
    }
}

#[test]
fn compact_widget_definition_draws_the_bar_field_and_its_syntax_example() {
    use daedalus_proto::workbench::WidgetLibrary;

    let mut frame = Frame::widget_editor();
    frame
        .state
        .settings
        .receive_template_library(WidgetLibrary {
            revision: 1,
            templates: vec![],
        });

    let labels = frame.labels(320., 640.);
    assert!(!labels.iter().any(|label| label == "Bar fields"));
    let template_status = "No templates available";
    let status = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == template_status)
        .expect("compact template placeholder");
    let run = status.buffer.layout_runs().next().unwrap();
    assert_eq!(run.glyphs.last().unwrap().end, template_status.len());
    assert!(status.left + run.line_w <= status.bounds.right as f32);
    let caption = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Template")
        .expect("compact template caption");
    let run = caption.buffer.layout_runs().next().unwrap();
    assert_eq!(run.glyphs.last().unwrap().end, "Template".len());
    assert!(caption.left + run.line_w < status.left);
    frame
        .state
        .settings
        .activate(Control::CustomToggleFieldSelectors);
    frame.state.settings.set_focus(Control::CustomSummary);
    let labels = frame.labels(320., 640.);
    assert!(labels.iter().any(|label| label == "Bar fields"));
    assert!(labels.iter().any(|label| label == "source:field"));
    let settings = &mut frame.state.settings;
    let layout = settings.layout(settings.modal_rect(320., 640., 1.), 1.);
    let bar = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::CustomSummary)
        .expect("Bar fields")
        .1;
    assert_eq!(bar.height, crate::layout::FIELD_HEIGHT * layout.unit);
    assert!(bar.bottom() <= layout.hint.y);
    assert_eq!(settings.value(Control::CustomSummary), Some(""));
    settings.set_value(Control::CustomSummary, "ci:status");
    assert_eq!(settings.value(Control::CustomSummary), Some("ci:status"));
    let labels = frame.labels(320., 640.);
    assert!(
        labels.iter().any(|label| label.contains("ci:status")),
        "{labels:?}"
    );
    assert!(!labels.iter().any(|label| label == "source:field"));
}

#[test]
fn widget_appearance_fits_full_choice_labels_and_stacks_compact_fields() {
    let mut frame = Frame::widget_editor();
    frame.state.settings.activate(Control::CustomAppearance);
    for (width, height) in [(320., 640.), (900., 720.)] {
        frame.labels(width, height);
        let settings = &frame.state.settings;
        let layout = settings.layout(settings.modal_rect(width, height, 1.), 1.);
        let bounds = |control| {
            layout
                .controls
                .iter()
                .find(|(kind, _)| *kind == control)
                .unwrap()
                .1
        };
        let choices = &layout.widget_appearance_groups;
        assert_eq!(choices.len(), 4);
        let badge = bounds(Control::StyleChoice(
            daedalus_proto::workbench::WidgetStyle::Badge,
        ));
        assert_eq!(badge.height, crate::layout::BUTTON_HEIGHT * layout.unit);
        for label in ["Automatic", "Light + text"] {
            let item = frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == label)
                .unwrap();
            let run = item.buffer.layout_runs().next().unwrap();
            assert_eq!(
                run.glyphs.last().unwrap().end,
                label.len(),
                "{label} at {width}px"
            );
        }
        let (icon, width_field) = (bounds(Control::CustomIcon), bounds(Control::CustomWidth));
        if width == 320. {
            assert_eq!(icon.x, width_field.x);
            assert!(icon.bottom() < width_field.y);
        } else {
            assert_eq!(icon.y, width_field.y);
            assert!(icon.right() < width_field.x);
        }
        assert!(width_field.bottom() <= layout.hint.y);
    }
}

#[test]
fn compact_widget_elements_keeps_the_selected_element_and_its_actions_in_view() {
    let mut frame = Frame::widget_editor();
    frame.state.settings.activate(Control::CustomElements);
    frame
        .state
        .settings
        .activate(Control::CustomElementAddLabel);
    frame
        .state
        .settings
        .activate(Control::CustomElementAddLabel);

    let labels = frame.labels(320., 640.);
    for label in ["Previous", "Next", "Remove"] {
        assert!(labels.iter().any(|text| text == label), "{labels:?}");
    }
    let settings = &frame.state.settings;
    assert_eq!(
        settings.label(Control::CustomElementPrev),
        "Previous element"
    );
    assert_eq!(
        settings.label(Control::CustomElementRemove),
        "Remove element"
    );
    let layout = settings.layout(settings.modal_rect(320., 640., 1.), 1.);
    let bounds = |control| {
        layout
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1
    };
    let add = bounds(Control::CustomElementAddLabel);
    let add_button = bounds(Control::CustomElementAddButton);
    let remove = bounds(Control::CustomElementRemove);
    let earlier = bounds(Control::CustomElementEarlier);
    assert_eq!(
        add_button.height,
        crate::layout::BUTTON_HEIGHT * layout.unit
    );
    assert!(add_button.width >= 2. * add.width);
    assert_eq!(earlier.y, remove.y);
    assert!(remove.bottom() <= layout.hint.y);
    frame
        .state
        .settings
        .set_focus(Control::CustomToggleElementPreview);
    assert!(
        frame
            .labels(320., 640.)
            .iter()
            .any(|label| label == "Show preview")
    );
}

#[test]
fn compact_widget_json_error_shows_the_complete_message() {
    let mut frame = Frame::widget_editor();
    frame.state.settings.activate(Control::CustomAdvanced);
    let actions = Control::CustomAdvancedField(crate::settings::AdvancedField::Actions);
    frame.state.settings.set_value(actions, "[{");
    frame.state.settings.activate(Control::CustomPreview);
    let error = frame.state.settings.error.clone().expect("invalid JSON");
    frame.labels(320., 640.);
    assert_eq!(frame.state.settings.focus, actions);
    let message = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == error)
        .unwrap();
    let lines: Vec<_> = message.buffer.layout_runs().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines.last().unwrap().glyphs.last().unwrap().end,
        error.len()
    );
}

#[test]
fn compact_widget_id_error_shows_the_remedy() {
    let mut frame = Frame::widget_editor();
    frame.state.settings.activate(Control::CustomAdvanced);
    let id = Control::CustomAdvancedField(crate::settings::AdvancedField::Id);
    let error = "A widget with that ID already exists. Choose a different ID.";
    frame.state.settings.invalid_field = Some(id);
    frame.state.settings.error = Some(error.into());
    frame.labels(320., 640.);
    let message = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == error)
        .unwrap();
    let lines: Vec<_> = message.buffer.layout_runs().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        lines.last().unwrap().glyphs.last().unwrap().end,
        error.len()
    );
}

#[test]
fn settings_navigation_draws_shared_icons_before_its_labels() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.custom_supported = true;
    frame.state.settings.widget_workspace = frame.state.active_workspace_id;
    frame.state.settings.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document: WorkspaceDocument::new("Orbit".into()),
        repo_baseline: None,
    });
    let check = |frame: &mut Frame, controls: &[(Control, WorkbenchIcon)]| {
        for (width, height) in [
            (320., 460.),
            (320., 640.),
            (584., 460.),
            (640., 460.),
            (743., 460.),
            (1200., 460.),
        ] {
            frame.labels(width, height);
            let settings = &frame.state.settings;
            let layout = settings.layout(settings.modal_rect(width, height, 1.), 1.);
            for &(control, icon) in controls {
                let rect = layout
                    .controls
                    .iter()
                    .find(|(c, _)| *c == control)
                    .unwrap()
                    .1;
                let glyph = frame
                    .renderer
                    .modal_glyphs
                    .iter()
                    .find(|glyph| glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top))
                    .unwrap_or_else(|| panic!("missing {icon:?} for {control:?} at width {width}"));
                let label = frame
                    .renderer
                    .modal_items
                    .iter()
                    .find(|item| {
                        item.buffer.lines[0].text() == settings.label(control)
                            && rect.contains(item.left, item.top)
                            && item.left > glyph.left + glyph.width
                    })
                    .unwrap_or_else(|| panic!("missing label for {control:?} at width {width}"));
                assert_eq!(
                    label.buffer.metrics().font_size,
                    super::MODAL_BUTTON_FONT_SIZE_LOGICAL * layout.unit
                );
                if width == 320. && control == Control::AssignmentsPage {
                    assert_eq!(label.buffer.layout_runs().count(), 1);
                }
                let last = label.buffer.layout_runs().last().unwrap();
                assert!(
                    label
                        .buffer
                        .layout_runs()
                        .flat_map(|run| run.glyphs)
                        .all(|glyph| glyph.start < glyph.end),
                    "elided {control:?} at width {width}"
                );
                assert_eq!(
                    last.glyphs.last().unwrap().end,
                    settings.label(control).len(),
                    "clipped {control:?} at width {width}"
                );
                assert!(label.top + last.line_top + last.line_height <= rect.bottom() + 1.);
            }
        }
    };
    check(
        &mut frame,
        &[
            (Control::WorkspacePage, WorkbenchIcon::Folder),
            (Control::AssignmentsPage, WorkbenchIcon::Launch),
            (Control::WidgetsPage, WorkbenchIcon::Split),
            (Control::CustomWidgetsPage, WorkbenchIcon::Board),
            (Control::DiagnosticsPage, WorkbenchIcon::Activity),
            (Control::PreferencesPage, WorkbenchIcon::Settings),
            (Control::TemplatesPage, WorkbenchIcon::Copy),
            (Control::AgentDispatch, WorkbenchIcon::Board),
        ],
    );
    frame.state.settings.open_custom_page();
    frame.state.settings.activate(Control::CustomNew);
    check(
        &mut frame,
        &[
            (Control::CustomEditorDefinition, WorkbenchIcon::Output),
            (Control::CustomAppearance, WorkbenchIcon::Sun),
            (Control::CustomElements, WorkbenchIcon::Board),
            (Control::CustomAdvanced, WorkbenchIcon::Settings),
        ],
    );
    frame.labels(1200., 800.);
    let settings = &frame.state.settings;
    let layout = settings.layout(settings.modal_rect(1200., 800., 1.), 1.);
    for (control, icon) in [
        (Control::CustomBack, WorkbenchIcon::ChevronLeft),
        (Control::CustomPreview, WorkbenchIcon::Search),
        (Control::CustomSave, WorkbenchIcon::Save),
    ] {
        let rect = layout
            .controls
            .iter()
            .find(|(c, _)| *c == control)
            .unwrap()
            .1;
        assert!(
            frame
                .renderer
                .modal_glyphs
                .iter()
                .any(|glyph| { glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top) }),
            "missing {icon:?} for {control:?}"
        );
    }
}

#[test]
fn widget_management_draws_shared_icons_next_to_action_labels() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use daedalus_proto::workbench::{WidgetInstance, WorkbenchState, WorkspaceDocument};

    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.custom_supported = true;
    frame.state.settings.widget_workspace = frame.state.active_workspace_id;
    let mut document = WorkspaceDocument::new("Orbit".into());
    document.widgets.push(WidgetInstance {
        id: "worktree".into(),
        name: "Worktree".into(),
        pinned: false,
        template: None,
        definition: Some(Default::default()),
    });
    frame.state.settings.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    });
    frame.state.settings.open_custom_page();
    let labels = frame.labels(1000., 800.);
    let settings = &frame.state.settings;
    let layout = settings.layout(settings.modal_rect(1000., 800., 1.), 1.);

    let action_rows = [
        [
            Control::CustomEdit,
            Control::CustomDuplicate,
            Control::CustomPin,
        ],
        [
            Control::CustomMove,
            Control::CustomMoveLater,
            Control::CustomRemove,
        ],
    ];
    let rect_for = |control| {
        layout
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1
    };
    for row in action_rows {
        let [first, second, third] = row.map(rect_for);
        assert!(first.x < second.x && second.x < third.x);
        assert_eq!([first.y, second.y], [third.y; 2]);
    }
    assert!(rect_for(Control::CustomMove).y > rect_for(Control::CustomEdit).y);
    assert!(rect_for(Control::CustomInspect).y > rect_for(Control::CustomRemove).y);

    for (control, icon) in [
        (Control::CustomInspect, WorkbenchIcon::Output),
        (Control::CustomEdit, WorkbenchIcon::Edit),
        (Control::CustomDuplicate, WorkbenchIcon::Copy),
        (Control::CustomPin, WorkbenchIcon::Pin),
        (Control::CustomRemove, WorkbenchIcon::Close),
    ] {
        let rect = layout
            .controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1;
        assert!(labels.contains(&settings.label(control)));
        assert!(
            frame
                .renderer
                .modal_glyphs
                .iter()
                .any(|glyph| { glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top) }),
            "missing {icon:?} for {control:?}"
        );
    }
}

#[test]
fn terminal_footer_follows_viewport_capacity_independently_of_the_daemon_grid() {
    use crate::layout::{LayoutInput, compute_layout};

    let mut frame = Frame::new();
    let cell = frame.renderer.cell_size();
    let configure = |frame: &mut Frame, width, height| {
        frame.layout = compute_layout(&LayoutInput {
            window_w: width,
            window_h: height,
            scale_factor: 1.,
            cell_w: cell.0,
            cell_h: cell.1,
            sidebar_override: Some(true),
            has_top_banner: false,
            zoomed: false,
            focused_role: PaneRole::Agent,
            runner_has_failure: false,
        });
        let pane = frame
            .layout
            .panes
            .iter_mut()
            .find(|pane| pane.role == PaneRole::Agent)
            .unwrap();
        let before = pane.rows;
        pane.reserve_terminal_footer(1., cell);
        assert!(pane.rows < before);
        assert!(pane.viewport.bottom() <= pane.terminal_footer.unwrap().y);
        format!("{} × {}", pane.cols, pane.rows)
    };
    let shows_capacity = |frame: &mut Frame, width, height, expected: &str| {
        frame.labels(width, height);
        assert!(
            frame.renderer.chrome_items.iter().any(|item| {
                item.buffer.lines[0].text() == expected
                    && item.buffer.lines[0].attrs_list().defaults().weight
                        == glyphon::Weight::NORMAL
            }),
            "expected visible pane capacity {expected}"
        );
    };
    let expected = configure(&mut frame, 1200., 800.);
    assert_ne!(expected, "20 × 5");
    shows_capacity(&mut frame, 1200., 800., &expected);

    let pane_id = frame.state.pane_id_for_role(PaneRole::Agent).unwrap();
    frame
        .state
        .panes
        .get_mut(&pane_id)
        .unwrap()
        .apply_delta(daedalus_proto::GridDelta {
            terminal_modes: Default::default(),
            pane_id,
            seq: 2,
            cols: 76,
            rows: 14,
            cursor: Default::default(),
            dirty_rows: Vec::new(),
            history_generation: 0,
            scrollback_len: None,
            insight: None,
            activity: None,
        });
    shows_capacity(&mut frame, 1200., 800., &expected);

    let resized = configure(&mut frame, 1024., 640.);
    assert_ne!(resized, expected);
    shows_capacity(&mut frame, 1024., 640., &resized);
}

#[test]
fn add_agent_header_button_uses_the_workbench_control_weight() {
    let mut frame = Frame::new();
    frame.labels(1200., 800.);
    let label = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Add agent")
        .expect("visible agent header action");
    assert_eq!(
        label.buffer.lines[0].attrs_list().defaults().weight,
        glyphon::Weight::NORMAL
    );
    assert_eq!(label.buffer.metrics().font_size, 12.);
    let button = frame
        .layout
        .pane(PaneRole::Agent)
        .unwrap()
        .action_pill
        .unwrap();
    assert_eq!(button.height, crate::layout::BUTTON_HEIGHT);
    assert!(frame.renderer.toolbar_glyphs.iter().any(|glyph| {
        glyph.id == crate::renderer::workbench_icons::WorkbenchIcon::Add as u16
            && button.contains(glyph.left, glyph.top)
    }));
}

#[test]
fn preset_and_action_pickers_replace_the_previous_selection_and_empty_hint() {
    let mut frame = Frame::new();
    frame.state.picker.open = true;
    frame.state.picker.selected_index = 1;
    let labels = frame.labels(1200., 800.);
    assert_eq!(labels[0], "Add agent");
    assert!(
        labels
            .iter()
            .any(|label| label == AgentPreset::ALL[1].label())
    );
    assert!(
        labels
            .iter()
            .any(|label| label == AgentPreset::ALL[0].label())
    );
    frame.state.picker.open = false;
    frame.state.action_palette.open = true;
    let labels = frame.labels(1200., 800.);
    assert_eq!(labels[0], "Project actions");
    assert_eq!(labels.last().unwrap(), "Add actions in .daedalus.toml");
    frame.state.workspaces[0].manifest = Some(daedalus_proto::WorkspaceManifest {
        actions: vec![daedalus_proto::CustomAction {
            id: "test".into(),
            label: "Run tests".into(),
            target: daedalus_proto::PaneRole::Runner,
            command: "cargo test".into(),
            shortcut: Some("F6".into()),
        }],
        ..Default::default()
    });
    frame.state.open_action_palette();
    let labels = frame.labels(1200., 800.);
    assert_eq!(labels.last().unwrap(), "Run tests · Runner F6");
}

#[test]
fn worktree_dialog_reports_missing_branch_then_preserves_typed_suffix_on_resize() {
    let mut frame = Frame::new();
    frame.state.worktree_modal.open();
    assert!(frame.labels(1200., 800.).contains(&"feat/...".into()));
    assert_eq!(frame.state.worktree_modal.branch_for_submit(), None);
    assert!(
        frame
            .labels(1200., 800.)
            .contains(&"Enter a branch name".into())
    );
    frame
        .state
        .worktree_modal
        .push_text(&format!("{}-日本", "feature".repeat(24)));
    frame.state.connection = ConnectionState::Reconnecting;
    let labels = frame.labels(320., 240.);
    assert!(labels.contains(&"Waiting for daemon".into()));
    assert!(
        labels
            .iter()
            .any(|line| line.starts_with('…') && line.ends_with("-日本|"))
    );
    frame.state.connection = ConnectionState::Connected;
    assert!(
        frame
            .labels(1200., 800.)
            .iter()
            .any(|line| line.starts_with("Create"))
    );
}

#[test]
fn close_dialog_exposes_dirty_worktree_options_and_acknowledges_submission() {
    let mut frame = Frame::new();
    let cm = &mut frame.state.close_modal;
    cm.open = true;
    cm.workspace_name = "daedalus".into();
    let clean = frame.labels(1200., 800.);
    assert!(clean.contains(&"daedalus".into()));
    assert!(!clean.iter().any(|s| s.contains("Force")));
    let cm = &mut frame.state.close_modal;
    cm.branch = Some("feature".into());
    cm.is_dirty = true;
    cm.is_worktree = true;
    cm.remove_worktree = true;
    cm.has_compose = true;
    cm.compose_down = true;
    let labels = frame.labels(1200., 800.);
    for value in [
        "daedalus",
        "feature",
        "Stop Compose services (c)",
        "Remove Git worktree (w)",
        "Force remove dirty worktree (f)",
    ] {
        assert!(labels.contains(&value.to_owned()), "{labels:?}");
    }
    assert_eq!(labels.iter().filter(|label| *label == "✓").count(), 2);
    frame.state.close_modal.force_remove_worktree = true;
    frame.state.close_modal.submitting = true;
    let labels = frame.labels(300., 175.);
    assert!(labels.contains(&"Closing…".into()));
    assert!(labels.iter().any(|s| s.starts_with("Force removal")));
    assert_eq!(labels.iter().filter(|label| *label == "✓").count(), 3);
    assert!(!labels.iter().any(|s| s.starts_with("Enter: Confirm")));
}

#[test]
fn closing_an_exited_terminal_names_the_target_and_shows_its_state() {
    let mut frame = Frame::new();
    let id = frame.state.focused_pane_id().unwrap();
    let pane = &mut frame.state.panes.get_mut(&id).unwrap().summary;
    pane.session_name = Some("Unit tests".into());
    pane.status = daedalus_proto::PaneStatus::Exited { code: Some(9) };
    frame.state.terminal_close_modal.open(id);
    let labels = frame.labels(320., 310.);
    assert!(labels.contains(&"This terminal has already exited.".to_owned()));
    assert!(labels.contains(&"Exited 9 · Unit tests".to_owned()));
}

#[test]
fn search_frame_displays_query_case_and_received_empty_result() {
    let mut frame = Frame::new();
    let mut search = SearchState::new(frame.state.focused_pane_id().unwrap());
    search.push_text("compile");
    search.toggle_case();
    search.set_results(32, vec![]);
    frame.state.search = Some(search);
    let labels = frame.labels(1200., 800.);
    for expected in ["Search: compile", "No matches", "Match case (F4)"] {
        assert!(labels.contains(&expected.to_owned()), "{labels:?}");
    }
    assert_eq!(
        frame
            .renderer
            .modal_glyphs
            .iter()
            .map(|glyph| glyph.id)
            .collect::<Vec<_>>(),
        [
            crate::renderer::workbench_icons::WorkbenchIcon::ChevronUp as u16,
            crate::renderer::workbench_icons::WorkbenchIcon::ChevronDown as u16,
            crate::renderer::workbench_icons::WorkbenchIcon::Search as u16,
            // Find now exposes a permanent pointer dismissal in the bar.
            crate::renderer::workbench_icons::WorkbenchIcon::Close as u16,
            crate::renderer::workbench_icons::WorkbenchIcon::Check as u16,
        ]
    );
}

#[test]
fn compact_find_reserves_the_query_width_for_typed_text() {
    for (width, prompt, typed) in [
        (320., "Find ", "xparitymarker"),
        (1200., "Search: ", "Search: xparitymarker"),
    ] {
        let mut frame = Frame::new();
        frame.layout = crate::layout::compute_layout(&crate::layout::LayoutInput {
            window_w: width,
            window_h: 500.,
            scale_factor: 1.,
            cell_w: 8.,
            cell_h: 19.,
            sidebar_override: Some(false),
            has_top_banner: false,
            zoomed: true,
            focused_role: frame.state.focused_role,
            runner_has_failure: false,
        });
        frame
            .state
            .toggle_search(frame.state.focused_pane_id().unwrap());
        let empty_labels = frame.labels(width, 500.);
        assert!(
            empty_labels.contains(&prompt.to_owned()),
            "{width}px, expected {prompt:?}, got {empty_labels:?}"
        );
        let search = frame.state.search.as_mut().unwrap();
        search.set_query("xparitymarker".into());
        search.set_results(0, vec![]);
        let labels = frame.labels(width, 500.);
        assert!(labels.contains(&typed.to_owned()), "{labels:?}");
        let query = frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == typed)
            .unwrap();
        let visible_width = (query.bounds.right - query.bounds.left) as f32;
        let text_width = query.buffer.layout_runs().next().unwrap().line_w;
        assert!(
            text_width <= visible_width,
            "{width}px, query needs {text_width}px but has {visible_width}px"
        );
    }
}

#[test]
fn find_query_keeps_its_text_when_the_user_extends_a_selection() {
    let mut frame = Frame::new();
    let mut search = SearchState::new(frame.state.focused_pane_id().unwrap());
    search.push_text("find界");
    search.move_cursor(crate::text_edit::SearchMove::Left, true);
    frame.state.search = Some(search);

    let labels = frame.labels(1200., 800.);
    assert!(labels.contains(&"Search: find界".to_owned()), "{labels:?}");
    let theme = Theme::dark();
    let highlight = |frame: &Frame| {
        frame.renderer.modal_text_quads.iter().find_map(|quad| {
            (quad.color == theme.text_muted.with_alpha(0.24).to_array()).then_some(quad.rect)
        })
    };
    let partial = highlight(&frame).expect("Find paints the selected grapheme");
    frame.state.search.as_mut().unwrap().select_all();
    frame.labels(1200., 800.);
    let full = highlight(&frame).expect("Find paints the selected query");
    assert!(full[0] < partial[0]);
    assert!((full[0] + full[2] - partial[0] - partial[2]).abs() < 0.1);

    frame.state.search.as_mut().unwrap().place_cursor(0, false);
    frame.labels(1200., 800.);
    assert!(highlight(&frame).is_none());
}

#[test]
fn find_pointer_maps_the_shaped_text_to_query_offsets() {
    let mut frame = Frame::new();
    let mut search = SearchState::new(frame.state.focused_pane_id().unwrap());
    search.set_query("a界b".into());
    frame.state.search = Some(search);
    frame.labels(1200., 800.);

    let bar = frame.layout.terminal_search_bar(&frame.state, 1.).unwrap();
    let field = crate::layout::overlays::search_query_rect(bar);
    let item = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Search: a界b")
        .unwrap();
    let run = item.buffer.layout_runs().next().unwrap();
    let before_wide = run
        .cursor_position(&Cursor::new(0, "Search: a".len()))
        .unwrap();
    let after_wide = run
        .cursor_position(&Cursor::new(0, "Search: a界".len()))
        .unwrap();
    let search = frame.state.search.as_mut().unwrap();
    for (x, expected) in [
        (field.x + 4., 0),
        (item.left + before_wide, 1),
        (item.left + after_wide, 4),
    ] {
        assert_eq!(
            frame.renderer.find_query_index_at(field, search, x),
            Some(expected)
        );
    }
    search.set_query("different".into());
    assert_eq!(
        frame
            .renderer
            .find_query_index_at(field, search, field.x + 4.),
        None
    );
}

#[test]
fn runner_dialog_scrolls_through_a_single_long_output_line() {
    let mut frame = Frame::new();
    let prefix = "step 🚀 ".repeat(180);
    let output = format!("{prefix}FINAL_MARKER");
    frame.state.settings.open_runner_failure(
        frame.state.active_workspace_id.unwrap(),
        daedalus_proto::FailureTrace {
            pane_id: frame.state.focused_pane_id().unwrap(),
            exit_code: 9,
            command: None,
            cwd: None,
            output: output.clone(),
            captured_at_ms: 7,
            git_branch: None,
            git_diff_stat: None,
            runner_assignment: None,
        },
    );
    let (width, height) = (420., 360.);
    let actions = |settings: &crate::settings::SettingsDialog| {
        let layout = settings.layout(settings.modal_rect(width, height, 1.), 1.);
        assert!(
            layout.scrollbar.is_some(),
            "a single line may exceed the viewport"
        );
        layout
            .controls
            .into_iter()
            .filter(|(control, _)| matches!(control, Control::Cancel | Control::ForwardOutput))
            .collect::<Vec<_>>()
    };
    let before = actions(&frame.state.settings);
    assert!(frame.state.settings.scroll_output_key(
        &winit::keyboard::Key::Named(winit::keyboard::NamedKey::End),
        width,
        height,
        1.
    ));
    assert_eq!(frame.state.settings.focus, Control::Cancel);
    assert_eq!(actions(&frame.state.settings), before);
    frame.labels(width, height);
    assert!(
        frame
            .renderer
            .modal_items
            .iter()
            .any(|item| item.buffer.layout_runs().any(|run| {
                run.text == output && run.glyphs.iter().any(|glyph| glyph.start >= prefix.len())
            }))
    );
}

#[test]
fn runner_output_groups_metadata_and_output_in_compact_rows() {
    let mut frame = Frame::new();
    frame.state.settings.open_runner_failure(
        frame.state.active_workspace_id.unwrap(),
        daedalus_proto::FailureTrace {
            pane_id: frame.state.focused_pane_id().unwrap(),
            exit_code: 9,
            command: Some("test".into()),
            cwd: Some("/work".into()),
            output: "Expected marker\nActual marker".into(),
            captured_at_ms: 7,
            git_branch: Some("work".into()),
            git_diff_stat: Some("src/lib.rs | 2 +".into()),
            runner_assignment: None,
        },
    );
    let labels = frame.labels(1200., 800.);
    assert!(labels.windows(2).any(|pair| pair == ["Exit status", "9"]));
    assert!(labels.iter().any(|label| label == "Send to agent"));
    assert!(!labels.iter().any(|label| label == "Close"));
    let index = |name| labels.iter().position(|label| label == name).unwrap();
    assert!(index("test · Exit 9") < index("Output"));
    assert!(index("Output") < index("Expected marker"));
    assert!(index("Actual marker") < index("Branch"));
    assert!(index("Actual marker") < index("Git diff"));
    assert!(index("Git diff") < index("src/lib.rs | 2 +"));
    let icons: Vec<_> = frame
        .renderer
        .modal_glyphs
        .iter()
        .map(|glyph| glyph.id)
        .collect();
    use crate::renderer::workbench_icons::WorkbenchIcon;
    assert_eq!(
        icons,
        [
            WorkbenchIcon::Warning as u16,
            WorkbenchIcon::ChevronDown as u16,
            WorkbenchIcon::Close as u16,
            WorkbenchIcon::Forward as u16
        ]
    );
    let items = &frame.renderer.modal_items;
    for (heading, code) in [
        ("Output", "Expected marker"),
        ("Git diff", "src/lib.rs | 2 +"),
    ] {
        let heading = &items[index(heading)];
        let code = &items[index(code)];
        assert_eq!(code.left, heading.left);
        assert_eq!(
            code.buffer.lines[0].attrs_list().defaults().family,
            glyphon::Family::Monospace
        );
    }
    let settings = &frame.state.settings;
    let layout = settings.layout(settings.modal_rect(1200., 800., 1.), 1.);
    let body = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::CustomDetail(2))
        .unwrap()
        .1;
    assert_eq!(body.height, 22.);
    let diff = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::CustomDetail(8))
        .unwrap()
        .1;
    assert!((8. ..=14.).contains(&(layout.hint.y - diff.bottom())));
    let theme = Theme::dark();
    let (quads, base) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1200.,
        800.,
        1.,
        frame.renderer.cell_size(),
    );
    let close = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::Cancel)
        .unwrap()
        .1;
    assert_eq!((close.width, close.height), (29., 29.));
    assert_eq!(settings.label(Control::Cancel), "Close");
    assert_eq!(settings.focus, Control::Cancel);
    let overlay = &quads[base as usize..];
    assert!(
        !overlay
            .iter()
            .any(|quad| quad.rect == [close.x, close.y, close.width, close.height])
    );
    assert!(overlay.iter().any(|quad| {
        quad.rect == [close.x + 9.5, close.y + 23.5, 10., 1.]
            && quad.style[1] == 0.
            && quad.color == theme.text_primary.to_array()
    }));
    for (control, rect) in &layout.controls {
        if matches!(control, Control::CustomDetail(0 | 4..=6)) {
            assert!(!overlay.iter().any(|quad| {
                quad.rect[0] == rect.x + 11.
                    && quad.rect[1] + quad.rect[3] == rect.bottom()
                    && quad.color == theme.border_unfocused.to_array()
            }));
        }
    }
    assert!(overlay.iter().any(|quad| {
        quad.rect[0] == body.x
            && quad.rect[0] + quad.rect[2] == body.right()
            && quad.rect[1] == body.y - 2.
            && quad.rect[1] + quad.rect[3] >= body.bottom()
            && quad.color == theme.bg_pane.to_array()
    }));
}

#[test]
fn widget_output_uses_a_header_close_and_monospace_wells() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use daedalus_proto::workbench::{WidgetResult, WorkbenchState, WorkspaceDocument};
    let mut frame = Frame::new();
    frame.state.settings.open_widget_output(
        frame.state.active_workspace_id.unwrap(),
        WorkbenchState {
            revision: 0,
            document: WorkspaceDocument::new("Orbit".into()),
            repo_baseline: None,
        },
        0,
        WidgetResult {
            observed_keys: Default::default(),
            element_values: Default::default(),
            label: "Applied".into(),
            level: daedalus_proto::StatusLevel::Ok,
            details: vec![("Output".into(), "First line\nSecond line".into())],
        },
    );
    let labels = frame.labels(1000., 700.);
    assert!(!labels.iter().any(|label| label == "Close"));
    let icons: Vec<_> = frame
        .renderer
        .modal_glyphs
        .iter()
        .map(|glyph| glyph.id)
        .collect();
    assert_eq!(
        icons,
        [WorkbenchIcon::Output as u16, WorkbenchIcon::Close as u16]
    );
    let code = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "First line")
        .unwrap();
    assert_eq!(
        code.buffer.lines[0].attrs_list().defaults().family,
        glyphon::Family::Monospace
    );
    let settings = &frame.state.settings;
    let layout = settings.layout(settings.modal_rect(1000., 700., 1.), 1.);
    let close = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::Cancel)
        .unwrap()
        .1;
    assert!(close.y >= layout.title.y && close.bottom() <= layout.title.bottom());
    assert_eq!(settings.label(Control::Cancel), "Close");
    assert_eq!(settings.focus, Control::Cancel);
    let theme = Theme::dark();
    let (quads, base) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1000.,
        700.,
        1.,
        frame.renderer.cell_size(),
    );
    let focus = [
        close.x + (close.width - 10.) * 0.5,
        close.y + close.height * 0.5 + 9.,
        10.,
        1.,
    ];
    let overlay = &quads[base as usize..];
    let code_row = layout
        .controls
        .iter()
        .find(|(control, _)| *control == Control::CustomDetail(1))
        .unwrap()
        .1;
    assert!(overlay.iter().any(|quad| {
        quad.color == theme.bg_pane.to_array()
            && quad.rect[0] == code_row.x
            && quad.rect[1] <= code_row.y
            && quad.rect[2] == code_row.width
            && quad.rect[3] >= 2. * code_row.height
    }));
    assert!(overlay.iter().any(|quad| quad.rect == focus));
    assert!(
        !overlay
            .iter()
            .any(|quad| { quad.rect == [close.x, close.y, close.width, close.height] })
    );
    assert_eq!(layout.hint.height, 0.);
    let status = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "OK · Applied")
        .unwrap();
    assert_eq!(status.left, layout.section.x + 24.);
    assert_eq!(
        status.default_color,
        Theme::dark().text_muted.to_glyphon_color()
    );
}

#[test]
fn compact_launch_presets_fit_guidance_and_the_launch_button() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    let empty = frame.labels(320., 480.);
    assert!(
        empty
            .iter()
            .any(|label| label == "Add a command or agent preset.")
    );
    frame
        .state
        .settings
        .activate(Control::AddAgent(DefaultAgent::Claude));
    frame.labels(320., 480.);

    for label in [
        "Save & launch starts marked presets,",
        "or the open preset if none are marked.",
        "Launch claude",
        "claude · claude",
    ] {
        let item = frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == label)
            .unwrap_or_else(|| panic!("missing {label}"));
        let run = item.buffer.layout_runs().next().unwrap();
        assert_eq!(run.glyphs.last().unwrap().end, label.len(), "{label}");
    }

    frame.state.settings.set_value(Control::Name, "Reviewer");
    frame.labels(816., 560.);
    let label = "Save & launch Reviewer";
    let action = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == label)
        .expect("visible named launch action");
    let run = action.buffer.layout_runs().next().unwrap();
    assert_eq!(run.glyphs.last().unwrap().end, label.len());

    // One line of guidance sits in the middle of its band, clear of the rule above it.
    let dialog = &frame.state.settings;
    let band = dialog.layout(dialog.modal_rect(816., 560., 1.), 1.).hint;
    let summary = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Reviewer · claude")
        .expect("visible launch summary");
    assert!(summary.top - band.y >= 5., "{} {}", summary.top, band.y);
}

#[test]
fn launch_preset_shortcuts_keep_their_full_labels_and_icons_on_narrow_windows() {
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    let shortcuts = [
        (Control::Add, "Command"),
        (Control::AddAgent(DefaultAgent::Agy), "Agy"),
        (Control::AddAgent(DefaultAgent::Claude), "Claude"),
        (Control::AddAgent(DefaultAgent::Codex), "Codex"),
    ];
    for (width, compact) in [(320., true), (400., true), (500., false), (1100., false)] {
        frame.labels(width, 600.);
        let dialog = &frame.state.settings;
        let layout = dialog.layout(dialog.modal_rect(width, 600., 1.), 1.);
        let bounds = shortcuts.map(|(control, label)| {
            let rect = layout
                .controls
                .iter()
                .find(|(item, _)| *item == control)
                .unwrap()
                .1;
            let text = frame
                .renderer
                .modal_items
                .iter()
                .find(|item| {
                    item.buffer.lines[0].text() == label && rect.contains(item.left, item.top)
                })
                .unwrap();
            let run = text.buffer.layout_runs().next().unwrap();
            assert_eq!(
                run.glyphs.last().unwrap().end,
                label.len(),
                "{label} at {width}px"
            );
            assert!(
                frame.renderer.modal_glyphs.iter().any(|glyph| {
                    glyph.id == WorkbenchIcon::Add as u16
                        && rect.contains(glyph.left, glyph.top)
                        && glyph.left + glyph.width < text.left
                }),
                "missing icon for {label} at {width}px"
            );
            rect
        });
        assert_eq!(bounds[0].y, bounds[1].y);
        assert_eq!(bounds[2].y, bounds[3].y);
        assert_eq!(bounds[2].y > bounds[0].y, compact);
    }
}

#[test]
fn compact_launch_preset_labels_stay_above_the_focused_fields() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    let empty = frame.labels(320., 460.);
    assert!(
        !empty
            .iter()
            .any(|label| label == "Name" || label == "Add argument")
    );
    frame
        .state
        .settings
        .activate(Control::AddAgent(DefaultAgent::Claude));
    frame.state.settings.activate(Control::AddArgument);
    frame.state.settings.insert_text("first\n  second");
    for (control, caption) in [
        (Control::Name, "Name"),
        (Control::Role, "Role"),
        (Control::Executable, "Executable"),
        (Control::ExecutablePreset, "Executable preset"),
        (Control::Argument(0), "Argument 1"),
    ] {
        frame.state.settings.set_focus(control);
        frame.labels(320., 460.);
        let dialog = &frame.state.settings;
        let layout = dialog.layout(dialog.modal_rect(320., 460., 1.), 1.);
        let (_, edit) = layout
            .controls
            .iter()
            .find(|(item, _)| *item == control)
            .unwrap();
        assert!(
            edit.bottom() <= layout.hint.y,
            "{caption} reaches the footer"
        );
        assert!(
            frame.renderer.modal_items.iter().any(|item| {
                item.buffer.lines[0].text() == caption
                    && item.bounds.bottom as f32 <= edit.y + 1.
                    && item.bounds.bottom as f32 >= edit.y - 2.
            }),
            "{caption} is not above its field"
        );
        if control == Control::Argument(0) {
            let (_, remove) = layout
                .controls
                .iter()
                .find(|(item, _)| *item == Control::DropArgument(0))
                .unwrap();
            assert!(remove.y >= edit.y && remove.bottom() <= edit.bottom());
            assert_eq!(remove.height, crate::layout::BUTTON_HEIGHT * layout.unit);
            assert!(edit.right() < remove.x);
        }
    }
    let dialog = &mut frame.state.settings;
    dialog.set_focus(Control::Add);
    let layout = dialog.layout(dialog.modal_rect(640., 1200., 2.), 2.);
    let (_, caption) = layout
        .field_captions
        .iter()
        .find(|(control, _)| *control == Control::Name)
        .unwrap();
    dialog.click(
        caption.x + caption.width * 0.5,
        caption.y + caption.height * 0.5,
        640.,
        1200.,
        2.,
    );
    assert_eq!(dialog.focus, Control::Name);
}

#[test]
fn workspace_settings_fit_labeled_fields_at_compact_and_wide_widths() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.custom_supported = true;
    frame.state.settings.receive_workspace_settings(
        &daedalus_proto::workbench::WorkspaceDocument::new("Orbit".into()),
    );
    frame.state.settings.activate(Control::WorkspacePage);
    for (width, compact) in [(320., true), (1100., false)] {
        for control in [Control::WorkspaceName, Control::WorkspaceSplitWidth] {
            frame.state.settings.set_focus(control);
            frame.labels(width, 460.);
            let settings = &frame.state.settings;
            let layout = settings.layout(settings.modal_rect(width, 460., 1.), 1.);
            let field = layout
                .controls
                .iter()
                .find(|(c, _)| *c == control)
                .unwrap()
                .1;
            let caption = layout.field_captions.iter().find(|(c, _)| *c == control);
            assert_eq!(caption.is_some(), compact);
            if let Some((_, caption)) = caption {
                assert!(caption.bottom() <= field.y + 0.1);
            }
            assert!(field.bottom() <= layout.hint.y);
            let label = control.field_label().unwrap();
            let line = frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == label)
                .unwrap();
            let glyphs = line.buffer.layout_runs().next().unwrap().glyphs;
            assert_eq!(glyphs.last().unwrap().end, label.len());
        }
        frame.state.settings.set_focus(Control::Save);
        let labels = frame.labels(width, 620.);
        for value in ["Orbit", "55"] {
            assert!(
                labels.iter().any(|label| label == value),
                "{value} at {width}px"
            );
        }
    }
}

#[test]
fn preferences_show_font_units_and_separate_workspace_and_client_settings() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.activate(Control::PreferencesPage);
    let labels = frame.labels(1200., 800.);
    for label in ["Terminal font size (px)", "This workspace", "This client"] {
        assert_eq!(labels.iter().filter(|text| *text == label).count(), 1);
    }
}

#[test]
fn preferences_keep_the_rail_and_open_choices_within_short_viewports() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.custom_supported = true;
    for (width, height) in [(320., 430.), (1100., 330.)] {
        let dialog = &mut frame.state.settings;
        dialog.activate(Control::PreferencesPage);
        dialog.activate(Control::PreferenceAgent);
        let modal = dialog.modal_rect(width, height, 1.);
        let layout = dialog.layout(modal, 1.);
        assert!(layout.controls.iter().any(|(control, rect)| *control
            == Control::ChoosePreferenceAgent(crate::agent_preset::AgentPreset::Shell)
            && rect.bottom() <= layout.hint.y));
        assert!(
            layout
                .controls
                .iter()
                .filter(|(control, _)| control.is_settings_navigation())
                .all(|(_, rect)| rect.bottom() <= modal.bottom())
        );
        dialog.activate(Control::PreferenceAgent);
        dialog.set_focus(Control::PreferenceAgent);
        let labels = frame.labels(width, height);
        assert!(
            labels
                .iter()
                .any(|label| label == "Default agent for new workspaces")
        );
    }

    let dialog = &mut frame.state.settings;
    dialog.activate(Control::PreferenceAgent);
    let (width, height) = (320., 430.);
    let modal = dialog.modal_rect(width, height, 1.);
    let choice = Control::ChoosePreferenceAgent(crate::agent_preset::AgentPreset::Claude);
    for _ in 0..4 {
        assert_eq!(dialog.picker_expanded(Control::PreferenceAgent), Some(true));
        if dialog
            .layout(modal, 1.)
            .controls
            .iter()
            .any(|(control, _)| *control == choice)
        {
            break;
        }
        dialog.scroll_at(-1, width, height, 1.);
    }
    let rect = dialog
        .layout(modal, 1.)
        .controls
        .iter()
        .find(|(control, _)| *control == choice)
        .unwrap()
        .1;
    assert!(matches!(
        dialog.click(
            rect.x + rect.width * 0.5,
            rect.y + rect.height * 0.5,
            width,
            height,
            1.
        ),
        crate::settings::SettingsAction::SetPreferenceAgent(
            crate::agent_preset::AgentPreset::Claude
        )
    ));

    frame.state.settings.profile_preferences.theme =
        crate::theme::ThemePreference::Preset(crate::theme::ThemeName::CatppuccinMocha);
    let labels = frame.labels(420., 700.);
    assert!(labels.iter().any(|label| label == "Catppuccin Mocha"));
}

#[test]
fn wide_launch_preset_values_use_the_same_column() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame
        .state
        .settings
        .activate(Control::AddAgent(DefaultAgent::Claude));
    frame
        .state
        .settings
        .set_value(Control::Name, "Example preset");
    frame.state.settings.activate(Control::Role);
    frame
        .state
        .settings
        .activate(Control::ChooseRole(daedalus_proto::PaneRole::Runner));
    frame.state.settings.set_value(Control::Executable, "cargo");
    frame.state.settings.activate(Control::AddArgument);
    frame.state.settings.insert_text("first");
    frame.state.settings.set_focus(Control::Cancel);
    frame.labels(1200., 800.);
    let value_left = |value| {
        frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == value)
            .unwrap()
            .left
    };
    let expected = value_left("Example preset");
    for value in ["Runner", "cargo", "Cargo", "first"] {
        assert_eq!(value_left(value), expected);
    }
}

#[test]
fn pane_widget_settings_show_service_and_runner_groups() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.state.settings.activate(Control::WidgetsPage);
    frame.labels(1200., 800.);
    let labels: Vec<_> = frame
        .renderer
        .modal_items
        .iter()
        .filter_map(|item| item.buffer.lines.first().map(|line| line.text()))
        .collect();
    let service = labels
        .iter()
        .position(|label| *label == "Service")
        .expect("Service heading");
    let runner = labels
        .iter()
        .position(|label| *label == "Runner")
        .expect("Runner heading");
    assert!(service < runner);
}

#[test]
fn pane_widget_fields_align_captions_and_values() {
    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.activate(Control::WidgetsPage);
    settings.widgets.service_enabled = Some(true);
    settings.widgets.service.label = Some("Preview server".into());
    settings.widgets.runner.show_duration = Some(false);
    settings.set_focus(Control::Cancel);

    for (width, height) in [(1200., 800.), (460., 900.)] {
        frame.labels(width, height);
        let text = |value| {
            frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text() == value)
                .unwrap_or_else(|| panic!("missing separate text for {value} at {width} px"))
        };
        let enabled = text("Enabled");
        let label = text("Label");
        let duration = text("Show duration");
        let value = text("Preview server");
        assert_eq!(enabled.left, label.left);
        assert_eq!(enabled.left, duration.left);
        assert_eq!(text("Show").left, value.left);
        assert_eq!(text("Hide").left, value.left);
        assert_eq!(enabled.default_color, label.default_color);
        assert_eq!(duration.default_color, label.default_color);
        if width == 1200. {
            assert_eq!(text("Show warnings").default_color, label.default_color);
        }
    }
}

#[test]
fn workspace_status_selectors_align_with_text_values() {
    use daedalus_proto::{AgentState, PaneId};

    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    let agent = PaneId::new();
    settings.sync_status_targets(
        vec![(
            agent,
            "Review Agent · 1234abcd".into(),
            AgentState::Thinking,
        )],
        Some(agent),
        &[],
    );
    settings.activate(Control::StatusPage);
    settings.set_value(Control::StatusSource, "checks.local");
    settings.set_focus(Control::Cancel);
    assert!(
        frame
            .labels(1200., 800.)
            .iter()
            .any(|label| label == "Agent terminal")
    );
    let value_left = |value| {
        frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == value)
            .unwrap_or_else(|| panic!("missing separate text for {value}"))
            .left
    };
    let expected = value_left("checks.local");
    for value in ["Info", "Review Agent · 1234abcd", "Thinking"] {
        assert_eq!(value_left(value), expected);
    }
}

#[test]
fn settings_frame_draws_each_visible_argument_line() {
    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame
        .state
        .settings
        .activate(Control::AddAgent(DefaultAgent::Claude));
    frame.state.settings.activate(Control::AddArgument);
    frame.state.settings.insert_text("first\n  second");
    frame.labels(1200., 800.);
    let lines: Vec<_> = frame
        .renderer
        .modal_items
        .iter()
        .filter_map(|item| item.buffer.lines.first().map(|line| line.text()))
        .collect();
    assert!(lines.contains(&"first"));
    assert!(lines.contains(&"  second│"));
}

#[test]
fn settings_frame_shows_selected_command_and_validation_feedback() {
    use crate::renderer::workbench_icons::WorkbenchIcon;

    let mut frame = Frame::new();
    frame.state.settings.begin(vec![]);
    frame.labels(1200., 800.);
    let add = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Command")
        .unwrap();
    let icon = frame
        .renderer
        .modal_glyphs
        .iter()
        .find(|glyph| {
            glyph.id == WorkbenchIcon::Add as u16
                && glyph.left >= add.bounds.left as f32
                && glyph.left + glyph.width < add.left
        })
        .unwrap();
    assert_eq!(
        frame
            .renderer
            .modal_glyphs
            .iter()
            .filter(|glyph| glyph.id == WorkbenchIcon::Add as u16)
            .count(),
        4 // The empty editor shows only the four preset shortcuts.
    );
    let width = add.buffer.layout_runs().next().unwrap().line_w;
    let left_gap = icon.left - add.bounds.left as f32;
    let right_gap = add.bounds.right as f32 - add.left - width;
    assert!(
        (left_gap - right_gap).abs() <= 2.0,
        "button gutters: {left_gap}, {right_gap}"
    );
    frame
        .state
        .settings
        .activate(Control::AddAgent(DefaultAgent::Codex));
    frame.labels(1200., 800.);
    let save = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Save")
        .unwrap();
    assert_eq!(
        save.buffer.lines[0].attrs_list().defaults().weight,
        glyphon::Weight::NORMAL
    );
    assert_eq!(
        save.default_color,
        Theme::dark().border_focused.to_glyphon_color()
    );
    frame.state.settings.set_focus(Control::Executable);
    frame.state.settings.set_value(Control::Executable, "");
    frame.state.settings.activate(Control::Save);
    let hint = frame.state.settings.error.clone().unwrap();
    let labels = frame.labels(900., 650.);
    assert!(labels.iter().any(|s| s.contains(&hint)), "{labels:?}");
}

#[test]
fn widget_editor_aligns_full_width_field_values() {
    use daedalus_proto::workbench::{WorkbenchState, WorkspaceDocument};

    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.open_custom_page();
    settings.custom.accept_snapshot(WorkbenchState {
        revision: 0,
        document: WorkspaceDocument::new("Orbit".into()),
        repo_baseline: None,
    });
    settings.custom.create();
    settings.activate(Control::CustomToggleFieldSelectors);
    settings.set_value(Control::CustomName, "Git worktree");
    settings.set_value(Control::CustomSummary, "main:branch");
    settings.set_value(Control::CustomDetails, "main:changes");
    settings.set_focus(Control::CustomSave);

    for size in [(1000., 800.), (420., 600.)] {
        let value_positions = [
            (Control::CustomName, "Git worktree"),
            (Control::CustomSummary, "main:branch"),
            (Control::CustomDetails, "main:changes"),
        ]
        .map(|(control, value)| {
            // Compact settings can scroll longer forms. Focus brings the field into view.
            frame.state.settings.set_focus(control);
            frame.labels(size.0, size.1);
            frame
                .renderer
                .modal_items
                .iter()
                .find(|item| item.buffer.lines[0].text().strip_suffix('│') == Some(value))
                .unwrap_or_else(|| panic!("missing {value} at {size:?}"))
                .left
        });
        assert_eq!(value_positions, [value_positions[0]; 3]);
    }
}

#[test]
fn widget_report_uses_flat_readings_and_wraps_long_values() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{WidgetDisplay, WidgetResult, WorkbenchState, WorkspaceDocument},
    };
    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.custom_supported = true;
    settings.open_custom_page();
    let mut document = WorkspaceDocument::new("Build".into());
    document
        .widgets
        .push(pinned_widget("Pipeline", WidgetDisplay::default()));
    settings.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    });
    assert!(settings.custom.open_details(0));
    let value = "Workspace settings contain an invalid reference. Open the saved launch preset and review its arguments before continuing.";
    settings.custom.preview = Some(WidgetResult {
        label: "Needs review".into(),
        level: StatusLevel::Warn,
        details: vec![("Config check".into(), value.into())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    });
    settings.set_focus(Control::CloseSettings);

    let (width, height) = (400., 640.);
    frame.labels(width, height);
    let status = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Warning · Needs review")
        .unwrap();
    let caption = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Config check")
        .unwrap();
    let reading = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == value)
        .unwrap();
    let theme = Theme::dark();
    assert_eq!(caption.default_color, theme.text_muted.to_glyphon_color());
    assert_eq!(reading.default_color, theme.text_primary.to_glyphon_color());
    assert!(status.top < caption.top && caption.top < reading.top);
    assert_eq!(caption.left, reading.left);
    let runs = reading.buffer.layout_runs().collect::<Vec<_>>();
    assert!(runs.len() > 1);
    assert!(
        runs.last()
            .unwrap()
            .glyphs
            .iter()
            .any(|glyph| glyph.end == value.len())
    );

    let settings = &frame.state.settings;
    let (_, row) = settings
        .controls(settings.modal_rect(width, height, 1.))
        .find(|(control, _)| *control == Control::CustomDetail(0))
        .unwrap();
    let (quads, base) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        width,
        height,
        1.,
        frame.renderer.cell_size(),
    );
    assert!(!quads[base as usize..].iter().any(|quad| {
        let [x, y, w, h] = quad.rect;
        x >= row.x && y >= row.y && x + w <= row.right() && y + h <= row.bottom()
    }));
}

#[test]
fn compact_widget_report_scrolls_through_every_wrapped_line_of_one_reading() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{WidgetDisplay, WidgetResult, WorkbenchState, WorkspaceDocument},
    };
    use winit::keyboard::{Key, NamedKey};

    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.custom_supported = true;
    settings.open_custom_page();
    let mut document = WorkspaceDocument::new("Build".into());
    document
        .widgets
        .push(pinned_widget("Pipeline", WidgetDisplay::default()));
    settings.custom.accept_snapshot(WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    });
    assert!(settings.open_widget_report(0));
    let value = format!(
        "{}End of the report.",
        "Check the configured workspace. ".repeat(18)
    );
    settings.update_widget_detail_result(WidgetResult {
        label: "Needs review".into(),
        level: StatusLevel::Warn,
        details: vec![("Config check".into(), value.clone())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    });

    let (width, height, dpi) = (600., 480., 1.5);
    frame
        .renderer
        .resize(&frame.queue, width as u32, height as u32, dpi);
    let visible_glyphs = |frame: &Frame| {
        let reading = frame
            .renderer
            .modal_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == value)
            .expect("report reading is visible");
        reading
            .buffer
            .layout_runs()
            .filter(|run| {
                (reading.top + run.line_top).round() >= reading.bounds.top as f32
                    && (reading.top + run.line_top + run.line_height).round()
                        <= reading.bounds.bottom as f32 + 1.
            })
            .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.start..glyph.end))
            .collect::<Vec<_>>()
    };
    let scroll = |frame: &mut Frame, key| {
        assert!(
            frame
                .state
                .settings
                .scroll_output_key(&Key::Named(key), width, height, dpi)
        );
        frame.labels(width, height);
    };

    let labels = frame.labels(width, height);
    assert!(labels.iter().any(|label| label.starts_with("Last read · ")));
    let start = visible_glyphs(&frame);
    assert!(start.iter().any(|range| range.start == 0));
    assert!(!start.iter().any(|range| range.end == value.len()));
    let mut visited = start.clone();
    for _ in 0..value.len() {
        scroll(&mut frame, NamedKey::ArrowDown);
        visited.extend(visible_glyphs(&frame));
        if visited.iter().any(|range| range.end == value.len()) {
            break;
        }
    }
    assert!(
        value
            .char_indices()
            .all(|(at, ch)| ch.is_whitespace() || visited.iter().any(|range| range.contains(&at)))
    );
    scroll(&mut frame, NamedKey::End);
    assert!(
        visible_glyphs(&frame)
            .iter()
            .any(|range| range.end == value.len())
    );
    let settings = &frame.state.settings;
    assert_eq!(
        settings
            .controls(settings.modal_rect(width, height, dpi))
            .filter(|(control, _)| *control == Control::CustomDetail(0))
            .count(),
        1
    );
    scroll(&mut frame, NamedKey::Home);
    assert_eq!(visible_glyphs(&frame), start);
}

#[test]
fn import_review_styles_content_as_readable_summary() {
    use daedalus_proto::{
        StatusLevel, WorkspaceId,
        workbench::{WidgetResult, WorkspaceDocument, WorkspaceImportPreview},
    };

    let mut frame = Frame::new();
    let settings = &mut frame.state.settings;
    settings.begin(vec![]);
    settings.open_custom_page();
    settings.custom.sharing.active = true;
    let document = WorkspaceDocument::new("Orbit".into());
    settings.custom.sharing.import = Some(WorkspaceImportPreview {
        workspace_id: WorkspaceId::new(),
        revision: 1,
        incoming: document.clone(),
        current: document.clone(),
        proposed: document,
        linked: false,
        conflicts: vec![],
    });
    settings.custom.show_import_review(WidgetResult {
        label: "Orbit".into(),
        level: StatusLevel::Ok,
        details: vec![("Coding agent".into(), "codex".into())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    });

    let (width, height) = (1000., 800.);
    frame.labels(width, height);
    let theme = Theme::dark();
    let item = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Coding agent · codex")
        .unwrap();
    assert_eq!(item.default_color, theme.text_primary.to_glyphon_color());
    let settings = &frame.state.settings;
    let (_, row) = settings
        .controls(settings.modal_rect(width, height, 1.))
        .find(|(control, _)| *control == Control::CustomDetail(0))
        .unwrap();
    assert!(!settings.enabled(Control::CustomDetail(0)));
    let (quads, base) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        width,
        height,
        1.,
        frame.renderer.cell_size(),
    );
    assert!(quads[base as usize..].iter().any(|quad| {
        quad.rect[0] >= row.x
            && quad.rect[0] + quad.rect[2] <= row.right()
            && quad.rect[1] >= row.y
            && quad.rect[1] + quad.rect[3] <= row.bottom()
            && quad.rect[2] > row.width * 0.5
            && quad.rect[3] <= 1.
    }));
}

#[test]
fn font_and_dpi_changes_rebuild_cached_terminal_rows_and_prune_closed_panes() {
    let mut frame = Frame::new();
    let pane = frame.state.focused_pane_id().unwrap();
    frame.labels(1200., 800.);
    let initial_size = frame.renderer.cell_size();
    assert!(!frame.renderer.set_font_size(frame.renderer.font_size()));
    assert!(frame.renderer.pane_buffers.contains_key(&pane));
    assert!(frame.renderer.set_font_size(50.));
    assert_eq!(frame.renderer.font_size(), 32.);
    assert!(frame.renderer.cell_size().1 > initial_size.1);
    assert!(frame.renderer.pane_buffers.is_empty());
    frame.labels(1200., 800.);
    assert_eq!(
        frame.renderer.pane_buffers[&pane].rows[0].lines[0].text(),
        "abc"
    );
    let larger_size = frame.renderer.cell_size();
    frame.renderer.resize(&frame.queue, 1200, 800, 2.);
    assert!(frame.renderer.cell_size().1 > larger_size.1);
    assert!(frame.renderer.pane_buffers.is_empty());
    frame.labels(1200., 800.);
    frame.renderer.resize(&frame.queue, 640, 480, 2.);
    assert!(frame.renderer.pane_buffers.contains_key(&pane));
    frame.state.panes.remove(&pane);
    frame.labels(640., 480.);
    assert!(frame.renderer.pane_buffers.is_empty());
}

#[test]
fn zoomed_headers_switch_from_default_role_tabs_to_named_sessions_with_a_close_target() {
    use crate::layout::{LayoutInput, compute_layout};
    use daedalus_proto::PaneRole;
    let mut frame = Frame::new();
    frame.state.set_zoomed(true);
    frame.layout = compute_layout(&LayoutInput {
        window_w: 1200.,
        window_h: 800.,
        scale_factor: 1.,
        cell_w: 8.,
        cell_h: 19.,
        sidebar_override: Some(false),
        has_top_banner: false,
        zoomed: true,
        focused_role: PaneRole::Agent,
        runner_has_failure: false,
    });
    frame.labels(1200., 800.);
    let theme = Theme::dark();
    for (role, color) in [
        ("Agent", theme.border_focused),
        ("Runner", theme.text_muted),
        ("Service", theme.text_muted),
    ] {
        assert!(
            frame
                .renderer
                .chrome_items
                .iter()
                .any(|item| item.buffer.lines[0].text() == role
                    && item.default_color == color.to_glyphon_color())
        );
    }
    let active = frame.state.focused_pane_id().unwrap();
    frame.state.panes.get_mut(&active).unwrap().unread_attention = true;
    let entries = [
        (active, "Next ›".into()),
        (PaneId::new(), "Test suite".into()),
    ];
    frame
        .layout
        .set_named_tabs(&entries, Some(active), None, 1.);
    frame.labels(1200., 800.);
    assert!(
        frame.renderer.chrome_items.iter().any(|item| {
            item.buffer.lines[0].text() == "●"
                && item.bounds.left == frame.layout.named_tabs[0].rect.x.floor() as i32
        }),
        "a session matching the pager caption still draws its unread marker"
    );
    for tab in &frame.layout.named_tabs {
        let item = frame
            .renderer
            .chrome_items
            .iter()
            .find(|i| i.buffer.lines[0].text() == tab.label)
            .unwrap();
        assert_eq!(item.bounds.left, tab.rect.x.floor() as i32);
        assert_eq!(
            item.default_color,
            if tab.kind.session() == Some(active) {
                theme.border_focused
            } else {
                theme.text_muted
            }
            .to_glyphon_color()
        );
    }
    let close = frame
        .renderer
        .toolbar_glyphs
        .iter()
        .find(|glyph| glyph.id == crate::renderer::workbench_icons::WorkbenchIcon::Close as u16)
        .unwrap();
    let (pane, button) = frame.layout.close_tab.unwrap();
    assert_eq!(pane, active);
    assert_eq!(
        close.left + close.width * 0.5,
        button.x + button.width * 0.5
    );
    assert_eq!(
        close.top + close.height * 0.5,
        button.y + button.height * 0.5
    );
}

#[test]
fn split_headers_show_the_same_preset_names_as_tabs() {
    let mut frame = Frame::new();
    let id = frame.state.focused_pane_id().unwrap();
    frame.state.panes.get_mut(&id).unwrap().agent_preset = Some(AgentPreset::Codex);
    frame.labels(1200., 800.);
    assert!(
        frame
            .renderer
            .chrome_items
            .iter()
            .any(|item| { item.buffer.lines[0].text() == "Codex  repo" })
    );
}

#[test]
fn process_tab_status_uses_the_same_ink_in_focus_and_split() {
    use crate::layout::{NamedTab, TabKind};
    use daedalus_proto::PaneStatus;

    let mut frame = Frame::new();
    let mut runner = frame
        .state
        .pane_for_role(PaneRole::Agent)
        .unwrap()
        .summary
        .clone();
    runner.id = PaneId::new();
    runner.role = PaneRole::Runner;
    let id = runner.id;
    frame.state.register_pane(runner, false);
    frame.layout.panes[0].has_split_tabs = true;
    frame.layout.named_tabs = vec![NamedTab {
        kind: TabKind::Session(id),
        label: "Runner".into(),
        rect: Rect::new(280., 40., 125., 26.),
    }];
    let theme = Theme::dark();
    for zoomed in [true, false] {
        frame.state.set_zoomed(zoomed);
        for status in [
            PaneStatus::Starting,
            PaneStatus::Idle,
            PaneStatus::Busy,
            PaneStatus::Exited { code: Some(4) },
        ] {
            frame.state.panes.get_mut(&id).unwrap().summary.status = status;
            frame.labels(1200., 800.);
            let item = |text| {
                frame
                    .renderer
                    .chrome_items
                    .iter()
                    .find(|item| item.buffer.lines[0].text() == text && item.bounds.left == 280)
                    .expect("Runner tab text")
            };
            let marker = item("●");
            assert_eq!(
                marker.default_color,
                crate::renderer::status_dot_color(status, &theme).to_glyphon_color()
            );
            assert_eq!(item("Runner").left - marker.left, 16.);
        }
    }
}

#[test]
fn narrow_focus_keeps_the_runner_label_beside_close() {
    use crate::layout::{LayoutInput, TabKind, TerminalTool, compute_layout};

    let mut frame = Frame::new();
    let agent = frame.state.focused_pane_id().unwrap();
    let mut runner = frame.state.panes[&agent].summary.clone();
    runner.id = PaneId::new();
    runner.role = PaneRole::Runner;
    let runner_id = runner.id;
    let mut service = runner.clone();
    service.id = PaneId::new();
    service.role = PaneRole::Service;
    let service_id = service.id;
    frame.state.register_pane(runner, false);
    frame.state.register_pane(service, false);
    frame.state.focus_clicked_pane(PaneRole::Runner);
    frame.state.set_zoomed(true);
    frame.layout = compute_layout(&LayoutInput {
        window_w: 320.,
        window_h: 580.,
        scale_factor: 1.,
        cell_w: 8.,
        cell_h: 19.,
        sidebar_override: Some(false),
        has_top_banner: false,
        zoomed: true,
        focused_role: PaneRole::Runner,
        runner_has_failure: false,
    });
    frame.layout.set_terminal_tools(
        PaneRole::Runner,
        &[
            TerminalTool::Find,
            TerminalTool::Older,
            TerminalTool::Actions,
            TerminalTool::TakeSize,
        ],
        0.,
        1.,
    );
    frame.layout.set_named_tabs(
        &[
            (agent, "Agent".into()),
            (runner_id, "Runner".into()),
            (service_id, "Service".into()),
        ],
        Some(runner_id),
        None,
        1.,
    );
    let (closing, close) = frame
        .layout
        .close_tab
        .expect("selected Runner close target");
    assert_eq!(closing, runner_id);
    let rect = frame
        .layout
        .named_tabs
        .iter()
        .find(|tab| tab.kind == TabKind::Session(runner_id))
        .unwrap()
        .rect;
    assert!(rect.width >= 53.);
    let label_room = rect.width - close.width - 2. * crate::layout::tab_label_padding(rect, 1.);
    assert!(label_room < 56.);
    frame.labels(320., 580.);
    assert!(frame.renderer.chrome_items.iter().any(|item| {
        item.buffer.lines[0].text() == "Runner" && item.bounds.left == rect.x.floor() as i32
    }));
    assert!(!frame.renderer.chrome_items.iter().any(|item| {
        item.buffer.lines[0].text() == "●" && item.bounds.left == rect.x.floor() as i32
    }));
}

#[test]
fn named_agent_tab_uses_a_leading_state_mark_without_preset_artwork() {
    use crate::layout::{NamedTab, TabKind};

    let mut frame = Frame::new();
    frame.state.set_zoomed(true);
    frame
        .layout
        .panes
        .retain(|pane| pane.role == PaneRole::Agent);
    let id = frame.state.focused_pane_id().unwrap();
    let pane = frame.state.panes.get_mut(&id).unwrap();
    pane.agent_preset = Some(AgentPreset::Claude);
    pane.unread_attention = true;
    let rect = Rect::new(280., 40., 132., 26.);
    frame.layout.named_tabs = vec![NamedTab {
        kind: TabKind::Session(id),
        label: "Claude".into(),
        rect,
    }];
    frame.labels(1200., 800.);
    let item = |text| {
        frame
            .renderer
            .chrome_items
            .iter()
            .find(|item| item.bounds.left == 280 && item.buffer.lines[0].text() == text)
            .expect("tab text")
    };
    assert!(item("●").left < item("Claude").left);
    assert_eq!(
        item("Claude").left,
        rect.x + crate::layout::tab_label_padding(rect, 1.) + 18.
    );
    assert!(frame.renderer.toolbar_glyphs.iter().all(|glyph| {
        !(glyph.left >= rect.x
            && glyph.left < rect.right()
            && glyph.top >= rect.y
            && glyph.top < rect.bottom())
    }));
}

#[test]
fn terminal_action_picker_draws_shared_row_icons_and_quiet_labels() {
    use crate::renderer::workbench_icons::WorkbenchIcon;
    use crate::state::{SessionAction, TerminalMenuAction};

    let mut frame = Frame::new();
    let pane = frame.state.focused_pane_id().unwrap();
    let actions = [
        (TerminalMenuAction::Copy, WorkbenchIcon::Copy),
        (TerminalMenuAction::Paste, WorkbenchIcon::Clipboard),
        (TerminalMenuAction::Close, WorkbenchIcon::Close),
    ];
    frame.state.action_palette.open = true;
    frame.state.action_palette.session_actions = Some(
        actions
            .into_iter()
            .map(|(action, _)| SessionAction::Terminal {
                pane,
                navigation: 0,
                action,
            })
            .collect(),
    );
    let labels = frame.labels(1200., 800.);
    for (_, icon) in actions {
        assert!(
            frame
                .renderer
                .modal_glyphs
                .iter()
                .any(|glyph| glyph.id == icon as u16)
        );
    }
    assert!(labels.iter().any(|label| label == "Terminal actions"));
    assert!(labels.iter().any(|label| label == "Close terminal"));
}

#[test]
fn new_workspace_heading_and_folder_stay_above_the_recent_projects() {
    let mut frame = Frame::new();
    let form = &mut frame.state.workspace_form;
    form.begin(std::path::Path::new("/home/dev"));
    let project = |name: &str, root: &str| daedalus_proto::RecentProject {
        name: name.into(),
        root_dir: root.into(),
        last_used: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        has_setup: true,
    };
    form.set_recent(vec![
        project("daedalus", "/home/tim/daedalus"),
        project("tim-vitepress", "/home/tim/tim-vitepress"),
    ]);
    let labels = frame.labels(1200., 800.);
    let at = |prefix: &str| {
        labels
            .iter()
            .position(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("{prefix} missing from {labels:?}"))
    };
    let title = at("New workspace");
    let folder = at("Folder");
    let name = at("Name (optional)");
    let heading = at("Recent projects");
    let first = at("daedalus   /home/tim/daedalus   just now");
    let second = at("tim-vitepress   /home/tim/tim-vitepress   just now");
    let create = at("Create only");
    assert!(title < folder && folder < name && name < heading);
    assert!(heading < first && first < second && second < create);

    frame.state.workspace_form.set_recent(Vec::new());
    let labels = frame.labels(1200., 800.);
    assert_eq!(labels[0], "New workspace");
    assert!(!labels.iter().any(|line| line == "Recent projects"));
    let form = &frame.state.workspace_form;
    let modal = form.modal_rect(1200., 800., 1.);
    use crate::{renderer::workbench_icons::WorkbenchIcon, workspace_form::Control};
    for (control, icon) in [
        (Control::CreateOnly, WorkbenchIcon::Folder),
        (Control::Save, WorkbenchIcon::Clipboard),
    ] {
        let rect = form
            .controls(modal)
            .into_iter()
            .find(|(c, _)| *c == control)
            .unwrap()
            .1;
        assert!(
            frame
                .renderer
                .modal_glyphs
                .iter()
                .any(|glyph| { glyph.id == icon as u16 && rect.contains(glyph.left, glyph.top) }),
            "missing {icon:?} for {control:?}"
        );
    }
}

#[test]
fn cargo_bar_and_layout_switch_keep_their_visible_labels() {
    let mut frame = Frame::new();
    frame.layout.cargo_bar = Some(Rect::new(0., 766., 1200., 34.));
    frame.layout.enable_layout_button(1.);
    for (zoomed, expected) in [(true, "Split"), (false, "Focus")] {
        frame.state.set_zoomed(zoomed);
        frame.labels(1200., 800.);
        let labels: Vec<_> = frame
            .renderer
            .chrome_items
            .iter()
            .map(|item| item.buffer.lines[0].text())
            .collect();
        for label in [expected, "Cargo Test", "Cargo Check"] {
            assert!(labels.contains(&label), "{label} missing from {labels:?}");
        }
    }
}

#[test]
fn custom_widget_chrome_renders_reports_icons_overflow_and_action_details() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetDefinition, WidgetDisplay, WidgetInstance, WidgetResult,
        WidgetSnapshot, WorkbenchState, WorkspaceDocument,
    };

    let mut frame = Frame::new();
    let id = frame.state.active_workspace_id.unwrap();
    let theme = Theme::dark();
    let cases = [
        (None, "Pending report"),
        (Some(StatusLevel::Info), "Status received"),
        (Some(StatusLevel::Ok), "Ready"),
        (Some(StatusLevel::Warn), "Needs attention"),
        (Some(StatusLevel::Error), "Failed"),
    ];
    let mut document = WorkspaceDocument::new("Widget reports".into());
    frame.layout.widget_bar = Some(Rect::new(0., 766., 1200., 34.));
    for (index, (level, label)) in cases.into_iter().enumerate() {
        let widget = WidgetInstance {
            id: format!("check-{index}"),
            name: if level.is_none() {
                label.into()
            } else {
                format!("Check {index}")
            },
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                display: WidgetDisplay {
                    icon: (index == 2).then(|| "★".into()),
                    ..Default::default()
                },
                actions: vec![NamedAction {
                    id: "details".into(),
                    label: "Open logs".into(),
                    action: WidgetAction::Logs {
                        role: daedalus_proto::PaneRole::Runner,
                    },
                }],
                ..Default::default()
            }),
        };
        if let Some(level) = level {
            frame.state.widget_results.push(WidgetSnapshot {
                workbench_revision: None,
                id: widget.id.clone(),
                result: WidgetResult {
                    label: label.into(),
                    level,
                    details: vec![],
                    observed_keys: Default::default(),
                    element_values: Default::default(),
                },
            });
        }
        document.widgets.push(widget);
        frame.layout.widget_buttons.push((
            Some(index),
            Rect::new(5. + 195. * index as f32, 771., 190., 24.),
        ));
    }
    frame
        .layout
        .widget_buttons
        .push((None, Rect::new(980., 771., 190., 24.)));
    let snapshot = WorkbenchState {
        revision: 1,
        document,
        repo_baseline: None,
    };
    frame.state.workbench = Some((id, snapshot.clone()));
    frame.state.settings.begin(Vec::new());
    frame.state.settings.custom_supported = true;
    frame.state.settings.open_custom_page();
    frame.state.settings.custom.accept_snapshot(snapshot);
    assert!(frame.state.settings.custom.open_details(4));
    frame.state.settings.custom.action_output = true;
    frame.state.settings.custom.preview = Some(WidgetResult {
        label: "Runner diagnostics".into(),
        level: StatusLevel::Error,
        details: vec![("Failure".into(), "compile error\ncheck the log".into())],
        observed_keys: Default::default(),
        element_values: Default::default(),
    });
    frame.state.settings.focus = Control::CustomRefresh;

    let modal = frame.labels(1200., 800.);
    for expected in [
        "Check 4",
        "Failure",
        "compile error",
        "check the log",
        "Open logs",
        "Refresh widget",
        "Error · Runner diagnostics",
    ] {
        assert!(
            modal.iter().any(|label| label == expected),
            "missing {expected}"
        );
    }
    let item = frame
        .renderer
        .modal_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "compile error")
        .unwrap();
    assert_eq!(
        item.buffer.lines[0].attrs_list().defaults().family,
        glyphon::Family::Monospace
    );
    let more = frame
        .layout
        .widget_buttons
        .iter()
        .find_map(|(slot, rect)| slot.is_none().then_some(*rect))
        .expect("visible More widgets button");
    let more_icon = frame
        .renderer
        .toolbar_glyphs
        .iter()
        .find(|glyph| {
            glyph.id == crate::renderer::workbench_icons::WorkbenchIcon::Board as u16
                && more.contains(glyph.left, glyph.top)
        })
        .expect("visible More widgets icon");
    let more_label = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "More widgets")
        .expect("visible More widgets label");
    assert!((more_label.left - more_icon.left - more_icon.width - 7.).abs() <= 0.5);
    let footer_items: Vec<_> = frame
        .renderer
        .chrome_items
        .iter()
        .filter(|item| item.bounds.top == 771)
        .map(|item| (item.buffer.lines[0].text(), item.default_color))
        .collect();
    let primary = theme.text_primary.to_glyphon_color();
    let muted = theme.text_muted.to_glyphon_color();
    assert_eq!(
        footer_items,
        [
            ("Pending report", primary),
            ("Check 1", primary),
            ("Status · Status received", muted),
            ("★ Check 2", primary),
            ("OK · Ready", muted),
            ("Check 3", primary),
            ("Warning · Needs attention", muted),
            ("Check 4", primary),
            ("Error · Failed", muted),
            ("More widgets", primary),
        ],
    );

    let prefix = "directory/".repeat(220);
    let path = format!("{prefix}config.toml");
    frame
        .state
        .settings
        .custom
        .preview
        .as_mut()
        .unwrap()
        .details = vec![("Path".into(), path.clone())];
    let (width, height) = (600., 700.);
    let modal = frame.labels(width, height);
    assert!(modal.iter().any(|label| label == "Path"));
    assert!(frame.state.settings.scroll_output_key(
        &winit::keyboard::Key::Named(winit::keyboard::NamedKey::End),
        width,
        height,
        1.,
    ));
    let modal = frame.labels(width, height);
    assert!(!modal.iter().any(|label| label == "Path"));
    assert!(frame.renderer.modal_items.iter().any(|item| {
        item.buffer.layout_runs().any(|run| {
            run.text == path && run.glyphs.iter().any(|glyph| glyph.start >= prefix.len())
        })
    }));
}

#[test]
fn styled_footer_renders_a_button_and_a_labeled_led() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        WidgetDefinition, WidgetDisplay, WidgetInstance, WidgetResult, WidgetSnapshot, WidgetStyle,
        WorkbenchState, WorkspaceDocument,
    };

    let mut frame = Frame::new();
    let theme = Theme::dark();
    let mut document = WorkspaceDocument::new("Styles".into());
    frame.layout.widget_bar = Some(Rect::new(0., 766., 1200., 34.));
    let button = Rect::new(8., 771., 200., 24.);
    let led = Rect::new(
        216.,
        771.,
        crate::layout::WIDGET_BUTTON_MIN_LOGICAL_WIDTH,
        24.,
    );
    for (style, name, rect) in [
        (WidgetStyle::Button, "Tests", button),
        (WidgetStyle::Led, "Endpoint", led),
    ] {
        frame
            .layout
            .widget_buttons
            .push((Some(document.widgets.len()), rect));
        document.widgets.push(WidgetInstance {
            id: name.into(),
            name: name.into(),
            pinned: true,
            template: None,
            definition: Some(WidgetDefinition {
                display: WidgetDisplay {
                    style,
                    ..Default::default()
                },
                ..Default::default()
            }),
        });
    }
    frame.state.workbench = Some((
        frame.state.active_workspace_id.unwrap(),
        WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        },
    ));
    frame.state.widget_results.push(WidgetSnapshot {
        workbench_revision: None,
        id: "Endpoint".into(),
        result: WidgetResult {
            label: "Ready".into(),
            level: StatusLevel::Ok,
            details: Vec::new(),
            observed_keys: Default::default(),
            element_values: Default::default(),
        },
    });

    frame.labels(1200., 800.);
    let led_text = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Endpoint")
        .unwrap();
    assert_eq!(led_text.left, led.x + 20.);
    let rendered = led_text.buffer.layout_runs().next().unwrap();
    assert!(rendered.glyphs.iter().any(|glyph| glyph.start == 0));
    let (quads, _) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1200.,
        800.,
        1.,
        (8., 19.),
    );
    let mut button_quads = quads
        .iter()
        .filter(|quad| quad.rect == [8., 771., 200., 24.]);
    assert!(button_quads.clone().any(|quad| quad.color
        == theme.border_focused.with_alpha(0.035).to_array()
        && quad.style[1] == 0.));
    assert!(button_quads.all(|quad| quad.style[1] == 0.));
    assert!(quads.iter().any(|quad| quad.rect == [223., 780., 6., 6.]
        && quad.color == theme.status_ok.to_array()
        && quad.style[0] == 3.));

    let (_, workspace) = frame.state.workbench.as_mut().unwrap();
    let endpoint = &mut workspace.document.widgets[1];
    endpoint.name = "Endpoint readiness and response time".into();
    endpoint
        .definition
        .as_mut()
        .unwrap()
        .display
        .appearance
        .status = daedalus_proto::workbench::WidgetStatusPresentation::Text;
    frame.state.widget_results[0].result.level = StatusLevel::Warn;
    frame.labels(1200., 800.);
    let warning = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Warning")
        .expect("narrow widget should show its complete severity word");
    let run = warning.buffer.layout_runs().next().unwrap();
    assert!(warning.left + run.line_w <= led.right());
    assert_eq!(warning.default_color, theme.status_busy.to_glyphon_color());
}

#[test]
fn composed_footer_paints_ordered_text_and_a_progress_fill() {
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetDefinition, WidgetDisplay, WidgetElement, WidgetField,
        WidgetInstance, WidgetResult, WidgetSnapshot, WorkbenchState, WorkspaceDocument,
    };

    let mut frame = Frame::new();
    let theme = Theme::dark();
    let mut document = WorkspaceDocument::new("Build".into());
    let field = |field: &str, label: &str| WidgetField {
        source: "build".into(),
        field: field.into(),
        label: Some(label.into()),
    };
    document.widgets.push(WidgetInstance {
        id: "build".into(),
        name: "Build pipeline".into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            display: WidgetDisplay {
                icon: Some("✓".into()),
                elements: vec![
                    WidgetElement::Label {
                        text: "Build pipeline".into(),
                    },
                    WidgetElement::Status,
                    WidgetElement::Counter {
                        field: field("failed", "Failures"),
                    },
                    WidgetElement::Progress {
                        field: field("passed", "Passed"),
                        max: 20,
                    },
                    WidgetElement::Button {
                        action: "logs".into(),
                    },
                ],
                ..Default::default()
            },
            actions: vec![NamedAction {
                id: "logs".into(),
                label: "Open logs".into(),
                action: WidgetAction::Logs {
                    role: daedalus_proto::PaneRole::Runner,
                },
            }],
            ..Default::default()
        }),
    });
    frame.state.widget_results.push(WidgetSnapshot {
        workbench_revision: None,
        id: "build".into(),
        result: WidgetResult {
            label: "Checks pending".into(),
            level: StatusLevel::Warn,
            details: Vec::new(),
            observed_keys: Default::default(),
            element_values: [(
                "build".into(),
                [
                    ("failed".into(), "3".into()),
                    ("passed".into(), "5.5".into()),
                ]
                .into(),
            )]
            .into(),
        },
    });
    frame.layout.set_widget_footer(
        Rect::new(0., 766., 1200., 34.),
        &document,
        &frame.state.widget_results,
        1.,
    );
    frame.state.workbench = Some((
        frame.state.active_workspace_id.unwrap(),
        WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        },
    ));

    frame.labels(1200., 800.);
    let footer: Vec<_> = frame
        .renderer
        .chrome_items
        .iter()
        .filter(|item| item.top >= 766.)
        .map(|item| item.buffer.lines[0].text())
        .collect();
    assert_eq!(
        footer,
        [
            "✓ Build pipeline",
            "Warning · Checks pending",
            "Failures: 3",
            "Passed: 5.5/20",
            "Open logs"
        ]
    );
    for (text, prefix) in [
        ("Failures: 3", "Failures: "),
        ("Passed: 5.5/20", "Passed: "),
    ] {
        let metric = frame
            .renderer
            .chrome_items
            .iter()
            .find(|item| item.buffer.lines[0].text() == text)
            .unwrap();
        let glyphs = metric.buffer.layout_runs().next().unwrap().glyphs;
        assert_eq!(glyphs.last().unwrap().end, text.len());
        for glyph in glyphs {
            let expected = if glyph.start < prefix.len() {
                theme.text_muted
            } else {
                theme.text_primary
            };
            assert_eq!(
                glyph.color_opt.unwrap_or(metric.default_color),
                expected.to_glyphon_color()
            );
        }
    }
    let (quads, _) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1200.,
        800.,
        1.,
        (8., 19.),
    );
    let details = frame
        .layout
        .widget_details_rect(0)
        .expect("visible widget details");
    assert!(frame.renderer.toolbar_glyphs.iter().any(|glyph| {
        glyph.id == crate::renderer::workbench_icons::WorkbenchIcon::Output as u16
            && details.contains(glyph.left, glyph.top)
    }));
    let row = frame.layout.widget_row(Some(0)).unwrap();
    let status = row.cells[1].bounds;
    let dot = quads
        .iter()
        .find(|quad| {
            let [x, y, width, height] = quad.rect;
            status.contains(x, y)
                && width == 6.
                && height == 6.
                && quad.color == theme.status_busy.to_array()
        })
        .expect("the warning has a colored status light");
    let status_text = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "Warning · Checks pending")
        .unwrap();
    assert!(status_text.left > dot.rect[0] + dot.rect[2]);
    assert_eq!(
        status_text.default_color,
        theme.text_muted.to_glyphon_color()
    );
    let action = row.cells[4].bounds;
    assert!(quads.iter().any(|quad| quad.rect
        == [action.x, action.y + 2., action.width, action.height - 4.]
        && quad.color == theme.border_focused.with_alpha(0.035).to_array()
        && quad.style[1] == 0.));
    assert!(!quads.iter().any(|quad| quad.rect
        == [action.x, action.y + 2., action.width, action.height - 4.]
        && quad.style[1] > 0.));
    let counter = row.cells[2].bounds;
    assert!(!quads.iter().any(|quad| quad.rect
        == [
            counter.x,
            counter.y + 2.,
            counter.width,
            counter.height - 4.
        ]));
    let progress = row.cells[3].bounds;
    assert!(quads.iter().any(|quad| {
        let [x, y, width, _] = quad.rect;
        progress.contains(x, y)
            && quad.color == theme.border_focused.with_alpha(0.62).to_array()
            && width > 0.
            && (width - (progress.width - (x - progress.x) * 2.) * (5.5 / 20.)).abs() < 0.1
    }));
}

fn pinned_widget(
    name: &str,
    display: daedalus_proto::workbench::WidgetDisplay,
) -> daedalus_proto::workbench::WidgetInstance {
    use daedalus_proto::workbench::{WidgetDefinition, WidgetInstance};

    WidgetInstance {
        id: name.into(),
        name: name.into(),
        pinned: true,
        template: None,
        definition: Some(WidgetDefinition {
            display,
            ..Default::default()
        }),
    }
}

#[test]
fn collapsed_composed_footer_keeps_its_implicit_status() {
    use daedalus_proto::{
        StatusLevel,
        workbench::{
            WidgetDisplay, WidgetElement, WidgetResult, WidgetSnapshot, WorkbenchState,
            WorkspaceDocument,
        },
    };

    let mut frame = Frame::new();
    let mut document = WorkspaceDocument::new("Compact".into());
    let mut widget = pinned_widget(
        "Pipeline",
        WidgetDisplay {
            elements: vec![WidgetElement::Label {
                text: "Long configured title ".repeat(20),
            }],
            ..Default::default()
        },
    );
    let display = &mut widget.definition.as_mut().unwrap().display;
    display.icon = Some("✓".into());
    document.widgets.push(widget);
    frame.state.widget_results.push(WidgetSnapshot {
        workbench_revision: None,
        id: "Pipeline".into(),
        result: WidgetResult {
            label: "Needs review".into(),
            level: StatusLevel::Error,
            details: vec![],
            observed_keys: Default::default(),
            element_values: Default::default(),
        },
    });
    frame.layout.cargo_bar = None;
    frame.layout.set_widget_footer(
        Rect::new(0., 766., 190., 34.),
        &document,
        &frame.state.widget_results,
        1.,
    );
    frame.state.workbench = Some((
        frame.state.active_workspace_id.unwrap(),
        WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        },
    ));
    assert!(frame.layout.widget_row(Some(0)).is_none());

    frame.labels(1200., 800.);
    let labels: Vec<_> = frame
        .renderer
        .chrome_items
        .iter()
        .filter(|item| item.bounds.top == 771)
        .map(|item| item.buffer.lines[0].text())
        .collect();
    assert_eq!(labels, ["✓ Pipeline", "Error · Needs review"]);
    let theme = Theme::dark();
    let (quads, _) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1200.,
        800.,
        1.,
        (8., 19.),
    );
    assert!(quads.iter().any(|quad| quad.rect[1] == 780.
        && quad.rect[2..] == [6., 6.]
        && quad.color == theme.status_err.to_array()));
}

#[test]
fn footer_width_preferences_leave_room_for_composed_content_and_overflow() {
    use daedalus_proto::workbench::{
        WidgetAppearance, WidgetDisplay, WidgetElement, WorkspaceDocument,
    };

    let (_, mut layout) = make_state_with_agent_row();
    layout.cargo_bar = None;
    let mut document = WorkspaceDocument::new("Widths".into());
    document.widgets = vec![
        pinned_widget(
            "Wide stand-alone widget",
            WidgetDisplay {
                appearance: WidgetAppearance {
                    width: Some(500),
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        pinned_widget(
            "Composition",
            WidgetDisplay {
                appearance: WidgetAppearance {
                    width: Some(110),
                    ..Default::default()
                },
                elements: vec![WidgetElement::Label {
                    text: "Configure lint rules".into(),
                }],
                ..Default::default()
            },
        ),
        pinned_widget("Neighbor", WidgetDisplay::default()),
    ];

    let mut layout_at = |width| {
        layout.set_widget_footer(Rect::new(0., 766., width, 34.), &document, &[], 1.);
        layout.clone()
    };
    let roomy = layout_at(1200.);
    assert_eq!(roomy.widget_buttons[0].1.width, 500.);
    assert!(roomy.widget_buttons[1].1.width > 110.);
    assert!(roomy.widget_row(Some(1)).is_some());

    // Keep room for the entire composition, including the report shortcut.
    let crowded = layout_at(690.);
    assert_eq!(crowded.widget_buttons.len(), 3);
    assert!(crowded.widget_buttons[0].1.width < 500.);
    assert_eq!(
        crowded.widget_buttons[1].1.width,
        roomy.widget_buttons[1].1.width
    );
    assert_eq!(
        crowded.widget_row(Some(1)).unwrap().cells[0].bounds.width,
        roomy.widget_row(Some(1)).unwrap().cells[0].bounds.width
    );
    assert!(crowded.widget_buttons[2].1.width >= 110.);
    assert!(crowded.widget_buttons[2].1.right() < 690.);
    let details = crowded.widget_details_rect(1).unwrap();
    assert!(crowded.widget_row(Some(1)).unwrap().cells[0].bounds.right() <= details.x);

    let compact = layout_at(360.);
    assert_eq!(compact.widget_buttons[1].0, Some(1));
    assert!(compact.widget_row(Some(1)).is_none());
    assert!(compact.widget_details_rect(1).is_none());

    let narrow = layout_at(340.);
    assert_eq!(narrow.widget_buttons.len(), 2);
    assert_eq!(narrow.widget_buttons[0].0, Some(0));
    assert_eq!(narrow.widget_buttons[1].0, None);
    assert!(narrow.widget_buttons[1].1.right() < 340.);
}

#[test]
fn widget_appearance_styles_footer_controls_and_preserves_status_meaning() {
    use crate::theme::Rgba;
    use daedalus_proto::StatusLevel;
    use daedalus_proto::workbench::{
        NamedAction, WidgetAction, WidgetAppearance, WidgetDensity, WidgetDisplay, WidgetElement,
        WidgetField, WidgetResult, WidgetSnapshot, WidgetStatusPresentation, WidgetStyle,
        WidgetSurface, WorkbenchState, WorkspaceDocument,
    };

    let theme = Theme::dark();
    let accent = Rgba::from_rgb_u8(0x74, 0x9f, 0xfa).to_array();
    let mut frame = Frame::new();
    frame.layout.cargo_bar = None;
    let mut document = WorkspaceDocument::new("Appearance".into());
    let mut build = pinned_widget(
        "Checks",
        WidgetDisplay {
            appearance: WidgetAppearance {
                accent: Some("#749FFA".into()),
                density: WidgetDensity::Compact,
                surface: WidgetSurface::Outline,
                status: WidgetStatusPresentation::Light,
                width: Some(460),
            },
            elements: vec![
                WidgetElement::Status,
                WidgetElement::Progress {
                    field: WidgetField {
                        source: "build".into(),
                        field: "passed".into(),
                        label: Some("Passed".into()),
                    },
                    max: 4,
                },
                WidgetElement::Button {
                    action: "logs".into(),
                },
            ],
            ..Default::default()
        },
    );
    build.definition.as_mut().unwrap().actions = vec![NamedAction {
        id: "logs".into(),
        label: "Open logs".into(),
        action: WidgetAction::Logs {
            role: daedalus_proto::PaneRole::Runner,
        },
    }];
    document.widgets = vec![
        build,
        pinned_widget(
            "Endpoint",
            WidgetDisplay {
                style: WidgetStyle::Led,
                appearance: WidgetAppearance {
                    density: WidgetDensity::Spacious,
                    status: WidgetStatusPresentation::Text,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        pinned_widget(
            "Flat label",
            WidgetDisplay {
                appearance: WidgetAppearance {
                    surface: WidgetSurface::Flat,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
    ];
    frame.state.widget_results = vec![
        WidgetSnapshot {
            workbench_revision: None,
            id: "Checks".into(),
            result: WidgetResult {
                label: "Checks pending".into(),
                level: StatusLevel::Warn,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: [("build".into(), [("passed".into(), "1".into())].into())].into(),
            },
        },
        WidgetSnapshot {
            workbench_revision: None,
            id: "Endpoint".into(),
            result: WidgetResult {
                label: "Serving".into(),
                level: StatusLevel::Ok,
                details: Vec::new(),
                observed_keys: Default::default(),
                element_values: Default::default(),
            },
        },
    ];
    frame.layout.set_widget_footer(
        Rect::new(0., 766., 1200., 34.),
        &document,
        &frame.state.widget_results,
        1.,
    );
    frame.state.workbench = Some((
        frame.state.active_workspace_id.unwrap(),
        WorkbenchState {
            revision: 1,
            document,
            repo_baseline: None,
        },
    ));

    frame.labels(1200., 800.);
    let [(_, build), (_, endpoint), (_, flat)] = frame.layout.widget_buttons[..] else {
        panic!("expected all three widget slots");
    };
    assert_eq!(build.width, 460.);
    let row = frame.layout.widget_row(Some(0)).unwrap();
    assert_eq!(row.cells[0].text, "Warning · Checks pending");
    assert_eq!(row.cells[1].bounds.x - row.cells[0].bounds.right(), 2.);
    assert!(
        !frame
            .renderer
            .chrome_items
            .iter()
            .any(|item| item.buffer.lines[0].text().contains("Checks pending"))
    );
    let endpoint_text = frame
        .renderer
        .chrome_items
        .iter()
        .find(|item| item.buffer.lines[0].text() == "OK · Serving")
        .unwrap();
    assert!(endpoint_text.left > endpoint.x + 20.);
    assert_eq!(
        endpoint_text.default_color,
        theme.status_ok.to_glyphon_color()
    );

    let (quads, _) = crate::renderer::collect_quads(
        &frame.state,
        &frame.layout,
        &theme,
        1200.,
        800.,
        1.,
        (8., 19.),
    );
    let button = row.cells[2].bounds;
    let button_surface = Rect::new(button.x, button.y + 2., button.width, button.height - 4.);
    assert!(quads.iter().any(
        |quad| quad.rect == [build.x, build.y, build.width, build.height]
            && quad.color == accent
            && quad.style[1] > 0.
    ));
    assert!(
        quads
            .iter()
            .filter(|quad| quad.rect
                == [
                    button_surface.x,
                    button_surface.y,
                    button_surface.width,
                    button_surface.height
                ])
            .all(|quad| quad.style[1] == 0.)
    );
    assert_eq!(
        quads
            .iter()
            .filter(|quad| quad.rect == [build.x, build.y, build.width, build.height])
            .count(),
        1
    );
    let status = row.cells[0].bounds;
    assert!(quads.iter().any(|quad| {
        let [x, y, width, height] = quad.rect;
        status.contains(x, y)
            && width == 6.
            && height == 6.
            && quad.color == theme.status_busy.to_array()
    }));
    let progress = row.cells[1].bounds;
    assert!(progress.width > build.width * 0.5);
    let details = frame.layout.widget_details_rect(0).unwrap();
    assert_eq!(button.right(), details.x - 2.);
    assert_eq!(details.right(), build.right());
    assert!(quads.iter().any(|quad| {
        let [x, y, _, height] = quad.rect;
        x == progress.x + 4.
            && progress.contains(x, y)
            && height == 2.
            && quad.color == Rgba(accent).with_alpha(0.62).to_array()
            && quad.style[0] > 0.
    }));
    assert!(
        !quads
            .iter()
            .any(|quad| quad.rect == [endpoint.x, endpoint.y, endpoint.width, endpoint.height])
    );
    assert!(
        !quads
            .iter()
            .any(|quad| flat.contains(quad.rect[0], quad.rect[1]))
    );

    let action = row.cells[2].bounds;
    frame.state.widget_results[0].result.label = "A refreshed report with a longer label".into();
    frame.state.widget_results[0]
        .result
        .element_values
        .get_mut("build")
        .unwrap()
        .insert("passed".into(), "0x10".into());
    let document = &frame.state.workbench.as_ref().unwrap().1.document;
    frame.layout.set_widget_footer(
        Rect::new(0., 766., 1200., 34.),
        document,
        &frame.state.widget_results,
        1.,
    );
    let row = frame.layout.widget_row(Some(0)).unwrap();
    assert_eq!(row.cells[1].text, "Passed: Unavailable");
    assert_eq!(row.cells[2].bounds, action);
}

#[test]
fn feedback_draft_review_displays_origin_destination_and_controls() {
    use crate::state::feedback::{DESTINATION, Draft};
    let mut frame = Frame::new();
    frame.state.feedback = Draft::new("agent", "Check this\nSecond line");
    for (width, height) in [(1200., 800.), (320., 192.)] {
        let labels = frame.labels(width, height);
        for expected in [
            "Review feedback drafted by an agent",
            DESTINATION,
            "Check this",
            "Second line",
            "Cancel",
            "Copy",
            "Copy & open GitHub",
        ] {
            assert!(
                labels.iter().any(|label| label == expected),
                "{expected:?} missing from {labels:?}"
            );
        }
    }
}
