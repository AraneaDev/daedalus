mod footer_widget;
mod frame_quads;
mod image_preview;
mod overlay_quads;
mod pane;
mod sidebar;
mod workbench_icons;
use sidebar::SidebarCards;
pub mod quads;
pub mod text;

use std::sync::Arc;

use daedalus_proto::{AgentState, ContainerHealth, PaneRole, PaneStatus, StatusLevel, WorkspaceId};
use winit::window::Window;

use crate::layout::{PaneRect, Rect, WorkspaceLayout};
use crate::state::ConnectionState;
use crate::state::{AppState, WorkspaceView};
use crate::theme::{Rgba, Theme};

use self::frame_quads::collect_prepared_quads;
pub use self::frame_quads::collect_quads;
#[cfg(test)]
use self::frame_quads::collect_sidebar_quads;
use self::quads::{QuadInstance, QuadPipeline, rgba_to_wgpu_clear_color};
use self::text::TextRenderer;

#[cfg(test)]
use crate::layout::overlays::close_modal_dirty_banner_rect;
use crate::layout::overlays::sanitize_scale;
pub use crate::layout::overlays::{
    close_modal_cancel_rect, close_modal_compose_rect, close_modal_confirm_rect,
    close_modal_force_rect, close_modal_worktree_rect, close_workspace_modal_rect, search_bar_rect,
    search_controls, worktree_button_rects, worktree_input_rect, worktree_modal_rect,
};
#[cfg(test)]
pub use crate::layout::picker::picker_modal_rect;
pub use crate::layout::picker::{action_palette_layout, picker_item_rect, picker_row_stride};

pub use crate::sidebar_content::format_git_status_suffix;

/// Formats `(label, color)` for an [`AgentState`] badge.
pub fn agent_state_badge(state: AgentState, theme: &Theme) -> (&'static str, Rgba) {
    let color = match state {
        AgentState::WaitingForApproval => theme.status_busy,
        AgentState::Thinking => theme.border_focused,
        AgentState::Idle => theme.status_ok,
        AgentState::Error => theme.status_err,
    };
    (agent_state_label(state), color)
}

pub fn agent_state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::WaitingForApproval => "Approval",
        AgentState::Thinking => "Thinking",
        AgentState::Idle => "Idle",
        AgentState::Error => "Error",
    }
}

/// Reserves space for Agent status text at the end of the tab strip.
pub fn pane_agent_status_rect(
    pane_rect: &PaneRect,
    label: &str,
    scale_factor: f32,
) -> Option<Rect> {
    if pane_rect.role != PaneRole::Agent {
        return None;
    }
    let s = sanitize_scale(scale_factor);
    let header = pane_rect.tab_strip(s);
    let right_edge = header.right() - 6.0 * s;
    let desired_w = ((label.chars().count() as f32) * 8.0 + 16.0) * s;
    let max_w = (right_edge - header.x - 24.0 * s).max(0.0);
    let label_w = desired_w.min(max_w);
    let row_height = header.height;
    let label_h = (row_height - 6.0 * s).clamp(0.0, 20.0 * s);
    if label_w >= 24.0 * s && label_h > 0.0 {
        Some(Rect::new(
            right_edge - label_w,
            header.y + (row_height - label_h) * 0.5,
            label_w,
            label_h,
        ))
    } else {
        None
    }
}

/// Formats a compact uppercase source tag for external tool badges (`[PHR]`, `[CAS]`, etc.).
pub fn format_external_source_tag(source: &str) -> String {
    let trimmed = source.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "phrourion" => "[PHR]".to_string(),
        "cassandra" => "[CAS]".to_string(),
        _ => {
            let short: String = trimmed
                .chars()
                .filter(|c| !c.is_whitespace())
                .take(3)
                .flat_map(|c| c.to_uppercase())
                .collect();
            if short.is_empty() {
                "[EXT]".to_string()
            } else {
                format!("[{short}]")
            }
        }
    }
}

pub(super) fn active_external_detail_preview(ws: &WorkspaceView) -> Option<String> {
    let (source, detail) = crate::sidebar_content::workspace_publisher_detail(ws)?;
    Some(format!("{} {detail}", format_external_source_tag(source)))
}

pub(super) fn workspace_branch_badge(ws: &WorkspaceView) -> Option<(String, bool)> {
    let is_wt = ws.slot_index > 0 || ws.git_status.is_some_and(|git| git.is_worktree);
    crate::sidebar_content::workspace_branch_label(ws).map(|label| (label, is_wt))
}

pub(super) fn sidebar_branch_badge_rect(row_rect: Rect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let left = row_rect.x + 49. * s;
    let width = (row_rect.right() - left - 6. * s).max(0.);
    Rect::new(left, row_rect.y + 24. * s, width, 16. * s)
}

pub(super) fn format_docker_health(containers: &[ContainerHealth]) -> Option<(String, bool)> {
    let (healthy, total) = crate::sidebar_content::docker_health_counts(containers)?;
    if healthy == total {
        Some((format!("{healthy}/{total} up"), true))
    } else {
        Some((format!("{healthy}/{total} up !"), false))
    }
}

pub(super) fn sidebar_docker_pill_rect(row_rect: Rect, scale_factor: f32) -> Rect {
    let s = sanitize_scale(scale_factor);
    let w = 64.0 * s;
    Rect::new(
        row_rect.right() - w - 6.0 * s,
        row_rect.y + 43. * s,
        w,
        15.0 * s,
    )
}

pub(super) fn external_status_color(level: StatusLevel, theme: &Theme) -> Rgba {
    match level {
        StatusLevel::Info => theme.border_focused,
        StatusLevel::Ok => theme.status_ok,
        StatusLevel::Warn => theme.status_busy,
        StatusLevel::Error => theme.status_err,
    }
}

pub(super) fn sidebar_external_badge_rect(
    row_rect: Rect,
    badge_idx: usize,
    badge_count: usize,
    scale_factor: f32,
) -> Rect {
    let s = sanitize_scale(scale_factor);
    let left_x = row_rect.x + 10.0 * s;
    let total_w = (row_rect.right() - 8.0 * s - left_x).max(0.0);
    let y = row_rect.y + 64.0 * s;
    let h = 16.0 * s;
    if badge_count <= 1 {
        Rect::new(left_x, y, total_w, h)
    } else {
        let gap = 4.0 * s;
        let w = ((total_w - gap) * 0.5).max(0.0);
        Rect::new(left_x + (badge_idx as f32) * (w + gap), y, w, h)
    }
}

fn push_rect_border(quads: &mut Vec<QuadInstance>, rect: Rect, thickness: f32, color: Rgba) {
    if rect.width <= 0.0 || rect.height <= 0.0 || thickness <= 0.0 {
        return;
    }
    let t = thickness.min(rect.width * 0.5).min(rect.height * 0.5);
    // Top
    quads.push(QuadInstance::from_xywh(
        rect.x, rect.y, rect.width, t, color,
    ));
    // Bottom
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.bottom() - t,
        rect.width,
        t,
        color,
    ));
    // Left
    quads.push(QuadInstance::from_xywh(
        rect.x,
        rect.y + t,
        t,
        (rect.height - 2.0 * t).max(0.0),
        color,
    ));
    // Right
    quads.push(QuadInstance::from_xywh(
        rect.right() - t,
        rect.y + t,
        t,
        (rect.height - 2.0 * t).max(0.0),
        color,
    ));
}

/// Keep colored label ink on an opaque surface; reserve tint for the outline.
fn push_chrome_badge(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    theme: &Theme,
    border_w: f32,
    accent: Rgba,
) {
    push_control(
        quads,
        rect,
        theme.bg_pane,
        accent,
        border_w,
        rect.height * 0.5,
    );
}

fn selection_background(theme: &Theme) -> Rgba {
    if *theme == Theme::dark() {
        Rgba::from_rgb_u8(0x16, 0x2b, 0x23)
    } else if *theme == Theme::from_preset(crate::theme::ThemeName::DaedalusLight) {
        Rgba::from_rgb_u8(0xe5, 0xf3, 0xeb)
    } else {
        theme.border_focused.with_alpha(0.03)
    }
}

fn push_control(
    quads: &mut Vec<QuadInstance>,
    rect: Rect,
    fill: Rgba,
    edge: Rgba,
    stroke: f32,
    radius: f32,
) {
    quads.push(QuadInstance::new(rect, fill).rounded(radius, 0.0, 0.04));
    quads.push(QuadInstance::new(rect, edge).rounded(radius, stroke, 0.0));
}

const BOARD_ACTION_ICON_SIZE: f32 = 14.;
const BOARD_ACTION_ICON_GAP: f32 = 7.;

struct ApprovalStyle {
    rect: Rect,
    focused: bool,
    hovered: bool,
}

fn approval_style(
    item: &crate::agent_board::Item,
    state: &AppState,
    scale: f32,
) -> Option<ApprovalStyle> {
    use crate::agent_board::Appearance;
    use unicode_width::UnicodeWidthStr;

    if item.appearance != Appearance::Approval {
        return None;
    }
    let action = item.action.as_ref()?;
    // Keep the label and focus underline compact inside the full input target.
    let hit = item.rect;
    let icon_span = BOARD_ACTION_ICON_SIZE + BOARD_ACTION_ICON_GAP;
    let width = hit
        .width
        .min((item.label.width() as f32 * 8. + 20. + icon_span) * scale);
    let height = hit.height.min(23. * scale);
    Some(ApprovalStyle {
        rect: Rect::new(hit.x, hit.y + (hit.height - height) / 2., width, height),
        focused: state.agent_board.focused.as_ref() == Some(action),
        hovered: state.agent_board.hovered_action.as_ref() == Some(action),
    })
}

fn push_focus_underline(quads: &mut Vec<QuadInstance>, rect: Rect, scale: f32, color: Rgba) {
    let inset = (8. * scale).min(rect.width * 0.25);
    let thickness = scale.max(1.).min(rect.height);
    quads.push(QuadInstance::from_xywh(
        rect.x + inset,
        rect.bottom() - thickness,
        rect.width - 2. * inset,
        thickness,
        color,
    ));
}

fn paint_scrollbar(
    quads: &mut Vec<QuadInstance>,
    track: Rect,
    thumb: Rect,
    theme: &Theme,
    scale: f32,
) {
    quads.push(QuadInstance::new(
        track,
        theme.border_unfocused.with_alpha(0.35),
    ));
    quads.push(QuadInstance::new(thumb, theme.text_muted).rounded(2. * scale, 0., 0.));
}

fn chrome_tooltip(
    state: &AppState,
    layout: &WorkspaceLayout,
    scale: f32,
) -> Option<(&'static str, Rect)> {
    if state.has_input_overlay() {
        return None;
    }
    use crate::agent_board::Action as BoardAction;
    let refresh = [
        (BoardAction::CheckBoard, "Refresh board", false),
        (
            BoardAction::Request(daedalus_proto::agent_bus::Request::List),
            "Refresh participants",
            true,
        ),
        (
            BoardAction::RefreshActivity,
            crate::agent_board::ACTIVITY_REFRESH_LABEL,
            true,
        ),
    ]
    .into_iter()
    .find(|(action, _, _)| {
        state.agent_board.hovered_action.as_ref() == Some(action)
            || state.agent_board.focused.as_ref() == Some(action)
    });
    let (label, button, header, inline) = if let Some(tool) = state.hover.terminal_tool {
        let (_, button) = layout
            .terminal_tools
            .iter()
            .find(|(visible, _)| *visible == tool)?;
        (
            tool.label(),
            *button,
            layout.pane(state.focused_role)?.header,
            false,
        )
    } else if state.hover.sidebar_sharing {
        let (_, button) = layout.sidebar_sharing?;
        let sidebar = layout.sidebar?;
        (
            "Sharing",
            button,
            Rect::new(sidebar.x, button.y, sidebar.width, button.height),
            false,
        )
    } else if let Some((action, label, inline)) = refresh {
        let board = layout.agent_board.as_ref()?;
        let button = board
            .items
            .iter()
            .find(|item| item.action.as_ref() == Some(&action) && item.refresh_icon_only(scale))?
            .visible_rect();
        (
            label,
            button,
            Rect::new(board.bounds.x, button.y, board.bounds.width, button.height),
            inline,
        )
    } else {
        let control = state.hover.workspace_control?;
        let header = layout.workspace_header?;
        let toolbar = layout.workspace_toolbar(scale)?;
        if control.is_view_tab() && toolbar.tabs_labeled {
            return None;
        }
        (control.label(state), toolbar.rect(control), header, false)
    };
    let preferred_width = (label.len() as f32 * 7. + 20.) * scale;
    let width = preferred_width.min(header.width);
    let height = if width < preferred_width { 44. } else { 25. } * scale;
    let after_button = button.right() + 4. * scale;
    if inline && after_button + width <= header.right() {
        return Some((
            label,
            Rect::new(
                after_button,
                button.y + (button.height - height) / 2.,
                width,
                height,
            ),
        ));
    }
    let left = (button.x + (button.width - width) / 2.).clamp(header.x, header.right() - width);
    Some((
        label,
        Rect::new(left, header.bottom() + 2. * scale, width, height),
    ))
}

fn status_dot_color(status: PaneStatus, theme: &Theme) -> Rgba {
    match status {
        PaneStatus::Idle => theme.status_ok.scale_luminance(0.75),
        PaneStatus::Busy => theme.status_busy,
        PaneStatus::Starting => theme.border_focused,
        PaneStatus::Exited { .. } => theme.text_muted,
    }
}

pub(super) fn banner_appearance(state: &AppState, theme: &Theme) -> (Rgba, Option<(String, Rgba)>) {
    if !state.workspace_banner_allowed() {
        return (theme.bg_header, None);
    }
    let message = if state.connection != ConnectionState::Connected {
        if let Some((msg, true, _)) = &state.toast.current {
            Some((msg.clone(), theme.status_err))
        } else {
            let label = if state.connection == ConnectionState::Connecting {
                "Connecting to daedalusd…"
            } else {
                "Reconnecting to daedalusd…"
            };
            Some((label.to_owned(), theme.status_busy))
        }
    } else if let Some((message, error, _)) = &state.toast.current {
        Some((
            message.clone(),
            if let Some(level) = state.toast.widget_level {
                match level {
                    StatusLevel::Info => theme.text_muted,
                    _ => external_status_color(level, theme),
                }
            } else if *error {
                theme.status_err
            } else {
                theme.status_ok
            },
        ))
    } else if !state.has_input_overlay() && state.widget_action_in_view() {
        Some((
            crate::state::WIDGET_ACTION_PROGRESS.into(),
            theme.text_muted,
        ))
    } else {
        None
    };
    (theme.bg_header, message)
}

#[allow(clippy::too_many_arguments)]
fn emit_cell_run_quad(
    quads: &mut Vec<QuadInstance>,
    viewport: Rect,
    row_y: f32,
    start_col: usize,
    end_col_excl: usize,
    cell_w: f32,
    cell_h: f32,
    color: Rgba,
) {
    if end_col_excl <= start_col {
        return;
    }
    let x = viewport.x + (start_col as f32) * cell_w;
    let w = (((end_col_excl - start_col) as f32) * cell_w).min((viewport.right() - x).max(0.0));
    if w > 0.0 {
        quads.push(QuadInstance::from_xywh(x, row_y, w, cell_h, color));
    }
}

/// Outcome when surface acquisition or presentation requires caller action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderError {
    /// Surface is lost or outdated and should be reconfigured.
    Reconfigure,
    /// Acquiring the next surface texture timed out.
    Timeout,
    /// A wgpu surface validation error occurred.
    Validation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameStatus {
    Presented,
    PresentedSuboptimal,
    Occluded,
}

#[derive(Default)]
struct PresentedRecap {
    workspace: Option<WorkspaceId>,
    targets: Vec<(Rect, crate::recap::RecapEntry)>,
}

impl PresentedRecap {
    fn publish(
        &mut self,
        workspace: Option<WorkspaceId>,
        targets: &[(Rect, crate::recap::RecapEntry)],
    ) {
        self.workspace = workspace;
        self.targets.clear();
        if workspace.is_some() {
            self.targets.extend_from_slice(targets);
        }
    }

    fn visible_for(&self, workspace: Option<WorkspaceId>) -> bool {
        self.workspace.is_some() && self.workspace == workspace
    }

    fn targets_for(&self, workspace: Option<WorkspaceId>) -> &[(Rect, crate::recap::RecapEntry)] {
        if self.visible_for(workspace) {
            &self.targets
        } else {
            &[]
        }
    }
}

/// Two-pass `wgpu` + `glyphon` GPU renderer for `daedalus-ui`.
pub struct GpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    scale_factor: f32,
    theme: Theme,
    quad_pipeline: QuadPipeline,
    text_renderer: TextRenderer,
    presented_recap: PresentedRecap,
    find_query_presented: bool,
}

impl GpuRenderer {
    pub fn find_query_index_at(
        &self,
        field: Rect,
        search: &crate::state::SearchState,
        x: f32,
    ) -> Option<usize> {
        if self.find_query_presented {
            self.text_renderer.find_query_index_at(field, search, x)
        } else {
            None
        }
    }

    pub fn new(
        window: Arc<Window>,
        theme: Theme,
        font_size: f32,
        font_family: Option<&str>,
    ) -> Result<Self, String> {
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale_factor = sanitize_scale(window.scale_factor() as f32);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });

        let surface = instance
            .create_surface(window)
            .map_err(|err| format!("failed to create wgpu surface: {err}"))?;

        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|err| format!("failed to create init runtime: {err}"))?;

        let (adapter, device, queue) = rt.block_on(async {
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: Some(&surface),
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .map_err(|err| format!("no compatible GPU adapter found: {err}"))?;

            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("daedalus-ui-device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::default(),
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                    memory_hints: wgpu::MemoryHints::Performance,
                    trace: wgpu::Trace::Off,
                })
                .await
                .map_err(|err| format!("failed to request GPU device: {err}"))?;

            Ok::<_, String>((adapter, device, queue))
        })?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported no supported texture formats".to_string())?;

        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let quad_pipeline = QuadPipeline::new(&device, format);
        let text_renderer = TextRenderer::new(
            &device,
            &queue,
            format,
            width,
            height,
            scale_factor,
            font_size,
            font_family,
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            scale_factor,
            theme,
            quad_pipeline,
            text_renderer,
            presented_recap: PresentedRecap::default(),
            find_query_presented: false,
        })
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn font_size(&self) -> f32 {
        self.text_renderer.font_size()
    }

    pub fn set_font_size(&mut self, font_size: f32) -> bool {
        self.text_renderer.set_font_size(font_size)
    }

    pub fn resize(&mut self, width: u32, height: u32, scale_factor: f32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.scale_factor = sanitize_scale(scale_factor);
        self.text_renderer
            .resize(&self.queue, width, height, self.scale_factor);
    }

    pub fn cell_size(&self) -> (f32, f32) {
        self.text_renderer.cell_size()
    }

    pub fn recap_targets(
        &self,
        workspace: Option<WorkspaceId>,
    ) -> &[(Rect, crate::recap::RecapEntry)] {
        self.presented_recap.targets_for(workspace)
    }

    pub fn recap_visible(&self, workspace: Option<WorkspaceId>) -> bool {
        self.presented_recap.visible_for(workspace)
    }

    pub fn render(
        &mut self,
        state: &mut AppState,
        layout: &WorkspaceLayout,
    ) -> Result<FrameStatus, RenderError> {
        let screen_w = self.config.width as f32;
        let screen_h = self.config.height as f32;
        let cell_size = self.text_renderer.cell_size();

        let cards = layout.sidebar.map(|sidebar| {
            SidebarCards::new(
                state,
                sidebar,
                self.scale_factor,
                &self.theme,
                layout.sidebar_content.as_ref(),
            )
        });
        let frame_quads::PreparedQuads {
            mut quads,
            mut base_quad_count,
            clips,
        } = collect_prepared_quads(
            state,
            layout,
            &self.theme,
            (screen_w, screen_h),
            self.scale_factor,
            cell_size,
            cards.as_ref(),
        );
        self.find_query_presented = false;
        self.text_renderer.prepare_with_sidebar(
            &self.device,
            &self.queue,
            state,
            layout,
            &self.theme,
            screen_w,
            screen_h,
            cards.as_ref(),
        );
        state.local_prompt.scroll_limit = self.text_renderer.local_prompt_scroll_limit;
        state.local_prompt.scroll = state
            .local_prompt
            .scroll
            .min(state.local_prompt.scroll_limit);
        let board_icons = &self.text_renderer.board_icon_quads;
        if !board_icons.is_empty() {
            let at = base_quad_count as usize;
            quads.splice(at..at, board_icons.iter().copied());
            base_quad_count += board_icons.len() as u32;
        }
        quads.extend_from_slice(&self.text_renderer.modal_text_quads);
        let total_quad_count = quads.len() as u32;
        self.quad_pipeline
            .prepare(&self.device, &self.queue, screen_w, screen_h, &quads);

        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Occluded => return Ok(FrameStatus::Occluded),
            wgpu::CurrentSurfaceTexture::Timeout => return Err(RenderError::Timeout),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                return Err(RenderError::Reconfigure);
            }
            wgpu::CurrentSurfaceTexture::Validation => return Err(RenderError::Validation),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("daedalus-frame-encoder"),
            });

        let clear_color =
            rgba_to_wgpu_clear_color(self.theme.bg_window, self.config.format.is_srgb());

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("daedalus-main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let mut first = 0;
            for (range, clip) in clips {
                self.quad_pipeline
                    .render_range(&mut render_pass, first..range.start);
                if let Some(bounds) = clip.intersection(Rect::new(0., 0., screen_w, screen_h)) {
                    let x = bounds.x.floor() as u32;
                    let y = bounds.y.floor() as u32;
                    render_pass.set_scissor_rect(
                        x,
                        y,
                        bounds.right().ceil() as u32 - x,
                        bounds.bottom().ceil() as u32 - y,
                    );
                    self.quad_pipeline
                        .render_range(&mut render_pass, range.clone());
                    render_pass.set_scissor_rect(0, 0, self.config.width, self.config.height);
                }
                first = range.end;
            }
            self.quad_pipeline
                .render_range(&mut render_pass, first..base_quad_count);

            // Pass 2: base text (terminal rows + UI chrome)
            self.text_renderer.render_base(&mut render_pass);

            // Overlay pass (same render pass): active modal or search bar above base text
            if total_quad_count > base_quad_count || state.has_input_overlay() {
                self.quad_pipeline
                    .render_range(&mut render_pass, base_quad_count..total_quad_count);
                self.text_renderer.render_modal(&mut render_pass);
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(frame);
        self.find_query_presented = true;
        self.text_renderer
            .publish_recap(&mut self.presented_recap, state);
        self.text_renderer.trim_atlas();
        Ok(if suboptimal {
            FrameStatus::PresentedSuboptimal
        } else {
            FrameStatus::Presented
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::layout::{LayoutInput, compute_layout, sidebar_workspace_rect};
    use crate::selection::{CellPos, Selection};
    use daedalus_proto::GitWorkspaceStatus;
    use daedalus_proto::{
        Cell, CellFlags, Color, CursorState, GridRow, GridSnapshot, PaneId, PaneSummary,
        WorkspaceId, WorkspaceInfo,
    };
    use std::collections::HashMap;
    use std::path::PathBuf;

    pub(crate) fn make_state_with_agent_row() -> (AppState, WorkspaceLayout) {
        let ws_id = WorkspaceId::new();
        let agent_id = PaneId::new();
        let ws = WorkspaceInfo {
            project: Default::default(),
            setup: None,
            default_panes_pending: None,
            id: ws_id,
            name: "main".to_string(),
            root_dir: PathBuf::from("/tmp/repo"),
            slot_index: 0,
            injected_env: HashMap::new(),
            panes: vec![PaneSummary {
                id: agent_id,
                workspace_id: ws_id,
                role: PaneRole::Agent,
                status: PaneStatus::Idle,
                cols: 20,
                rows: 5,
                cwd: Some(PathBuf::from("/tmp/repo")),
                last_exit_code: None,
                has_failure_trace: false,
                tab_activity: None,
                launch_preset: None,
                default_shell_fallback: None,
                session_name: None,
                agent_state: None,
            }],
            port_offset: 0,
            compose_project_name: None,
            compose_teardown_available: None,
            git_branch: None,
            git_status: None,
            bound_ports: Vec::new(),
            containers: Vec::new(),
            external_statuses: Vec::new(),
            manifest: None,
        };

        let mut state = AppState::new();
        state.connection = ConnectionState::Connected;
        state.set_workspaces(vec![ws]);

        let red = Color::Rgb(200, 30, 30);
        let row = GridRow {
            links: Vec::new(),
            wraps: false,
            wrap_column: None,
            row_index: 0,
            abs_row: 0,
            cells: vec![
                Cell {
                    text: "a".into(),
                    fg: Color::Default,
                    bg: red,
                    flags: CellFlags::UNDERLINE,
                    width: 1,
                },
                Cell {
                    text: "b".into(),
                    fg: Color::Default,
                    bg: red,
                    flags: CellFlags::empty(),
                    width: 1,
                },
                Cell {
                    text: "c".into(),
                    fg: Color::Default,
                    bg: Color::Default,
                    flags: CellFlags::STRIKETHROUGH,
                    width: 1,
                },
            ],
        };

        let pane = state.panes.get_mut(&agent_id).unwrap();
        pane.apply_snapshot(GridSnapshot {
            terminal_modes: Default::default(),
            activity: None,
            insight: None,
            pane_id: agent_id,
            seq: 1,
            cols: 20,
            rows: 5,
            cursor: CursorState {
                col: 1,
                row: 0,
                visible: true,
            },
            rows_data: vec![row],
            history_generation: 0,
            scrollback_len: 0,
        });
        pane.selection = Some(Selection::new(CellPos::new(0, 0), CellPos::new(2, 0)));

        state.zoomed = false;
        let layout = compute_layout(&LayoutInput {
            window_w: 1200.0,
            window_h: 800.0,
            scale_factor: 1.0,
            cell_w: 8.0,
            cell_h: 19.0,
            sidebar_override: Some(true),
            has_top_banner: false,
            zoomed: false,
            focused_role: PaneRole::Agent,
            runner_has_failure: false,
        });

        (state, layout)
    }

    #[test]
    fn recap_hit_targets_belong_to_the_last_presented_workspace_and_frame() {
        let workspace = WorkspaceId::new();
        let next_workspace = WorkspaceId::new();
        let mut presented = PresentedRecap::default();
        let mut pending = vec![(Rect::new(5., 10., 80., 10.), "Old activity".into())];
        presented.publish(Some(workspace), &pending);
        let old = pending[0].clone();

        // Preparing the next frame can move or replace rows even if acquisition fails.
        pending[0] = (Rect::new(5., 60., 80., 10.), "New activity".into());
        assert_eq!(presented.targets_for(Some(workspace)), [old]);
        assert!(presented.targets_for(Some(next_workspace)).is_empty());
        assert!(!presented.visible_for(None));

        presented.publish(Some(workspace), &pending);
        assert_eq!(presented.targets_for(Some(workspace)), pending);
        presented.publish(None, &pending);
        assert!(presented.targets_for(Some(workspace)).is_empty());
        assert!(!presented.visible_for(Some(workspace)));
    }

    #[test]
    fn exited_terminals_keep_their_name_and_output_and_hide_the_input_cursor() {
        use crate::state::terminal_title;
        let (mut state, layout) = make_state_with_agent_row();
        let pane_id = state.focused_pane_id().unwrap();
        let theme = Theme::dark();
        let has_cursor = |state: &AppState| {
            let (quads, _) = collect_quads(state, &layout, &theme, 1200., 800., 1., (8., 19.));
            quads
                .iter()
                .any(|q| q.color == theme.cursor_bg.with_alpha(0.65).to_array())
        };
        assert!(has_cursor(&state));
        assert_eq!(
            terminal_title("Reviewer".into(), PaneStatus::Idle),
            "Reviewer"
        );
        let output = state.panes[&pane_id].viewport_rows.clone();
        for (code, title) in [
            (Some(0), "Exited 0 · Reviewer"),
            (Some(17), "Exited 17 · Reviewer"),
            (None, "Exited · Reviewer"),
        ] {
            state.apply_server_event(daedalus_proto::ServerEvent::PaneExited {
                pane_id,
                exit_code: code,
            });
            assert_eq!(
                terminal_title("Reviewer".into(), state.panes[&pane_id].summary.status),
                title
            );
            assert!(!has_cursor(&state));
            assert_eq!(state.panes[&pane_id].viewport_rows, output);
        }
    }

    #[test]
    fn collect_quads_merges_adjacent_cell_backgrounds_and_splits_modal_overlay() {
        let (mut state, layout) = make_state_with_agent_row();
        let pane_id = state.pane_id_for_role(PaneRole::Agent).unwrap();
        let row = &mut state.panes.get_mut(&pane_id).unwrap().viewport_rows[0];
        row.cells[0].text = "界".into();
        row.cells[0].width = 2;
        row.cells.insert(
            1,
            Cell {
                text: String::new(),
                width: 0,
                ..Cell::default()
            },
        );
        let theme = Theme::dark();

        let (quads, base_count) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_count as usize, quads.len());

        // A wide red glyph and its narrow red neighbor form a single three-cell run.
        let red_rgba = Rgba::from_rgb_u8(200, 30, 30).to_array();
        let red_quads: Vec<&QuadInstance> = quads.iter().filter(|q| q.color == red_rgba).collect();
        assert_eq!(red_quads.len(), 1);
        assert!((red_quads[0].rect[2] - 24.0).abs() < 1e-4);

        // Selection quad for cols 0..=2 should have width 24.0 (3 * cell_w)
        let sel_quads: Vec<&QuadInstance> = quads
            .iter()
            .filter(|q| q.color == theme.selection_bg.to_array())
            .collect();
        assert_eq!(sel_quads.len(), 1);
        assert!((sel_quads[0].rect[2] - 24.0).abs() < 1e-4);

        // Opening the picker appends overlay quads strictly after base_quad_count
        state.picker.open = true;
        let (quads_with_modal, base_count_modal) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_count_modal, base_count);
        assert!(quads_with_modal.len() > base_count_modal as usize);
    }

    #[test]
    fn search_overlay_stays_inside_a_short_narrow_pane() {
        let (_, layout) = make_state_with_agent_row();
        let mut pane = *layout.pane(PaneRole::Runner).unwrap();
        pane.outer = Rect::new(240.0, 200.0, 80.0, 68.0);
        pane.header = Rect::new(240.0, 200.0, 80.0, 52.0);
        let bar = search_bar_rect(&pane, 2.0);
        assert!(bar.width > 0.0 && bar.height > 0.0);
        assert!(bar.x >= pane.outer.x && bar.right() <= pane.outer.right());
        assert!(bar.y >= pane.header.bottom() && bar.bottom() <= pane.outer.bottom());
    }

    #[test]
    fn connection_banner_distinguishes_startup_from_a_lost_session() {
        let theme = Theme::dark();
        let mut state = AppState::new();
        assert_eq!(
            banner_appearance(&state, &theme).1.unwrap().0,
            "Connecting to daedalusd…"
        );
        state.connection = ConnectionState::Connected;
        assert!(banner_appearance(&state, &theme).1.is_none());
        state.persistence_health =
            Some(daedalus_proto::PersistenceHealth::TemporarySnapshotRejected);
        assert!(banner_appearance(&state, &theme).1.is_none());
        state.show_toast("Workspace opened", false);
        let message = banner_appearance(&state, &theme).1.unwrap().0;
        assert_eq!(message, "Workspace opened");
        state.toast.current = None;
        state.connection = ConnectionState::Reconnecting;
        assert_eq!(
            banner_appearance(&state, &theme).1.unwrap().0,
            "Reconnecting to daedalusd…"
        );
    }

    #[test]
    fn disconnected_error_toast_renders_error_banner_instead_of_amber_reconnect() {
        let (mut state, _) = make_state_with_agent_row();
        state.connection = ConnectionState::Reconnecting;
        state.show_toast("daemon handshake failed", true);

        let layout = compute_layout(&LayoutInput {
            window_w: 1200.0,
            window_h: 800.0,
            scale_factor: 1.0,
            cell_w: 8.0,
            cell_h: 19.0,
            sidebar_override: Some(true),
            has_top_banner: true,
            zoomed: false,
            focused_role: PaneRole::Agent,
            runner_has_failure: false,
        });
        let theme = Theme::dark();
        let banner_rect = layout.banner.expect("banner rect should exist");

        let (quads, base) = collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        let quads = &quads[base as usize..];
        let expected_err_bg = theme.bg_header.to_array();
        let banner_quad = quads
            .iter()
            .find(|q| {
                (q.rect[0] - banner_rect.x).abs() < 1e-3
                    && (q.rect[1] - banner_rect.y).abs() < 1e-3
                    && (q.rect[2] - banner_rect.width).abs() < 1e-3
                    && (q.rect[3] - banner_rect.height).abs() < 1e-3
            })
            .expect("banner quad should be emitted");
        assert_eq!(banner_quad.color, expected_err_bg);

        let (bg, text_and_color) = banner_appearance(&state, &theme);
        assert_eq!(bg, theme.bg_header);
        assert!(quads.iter().any(|quad| quad.rect == banner_quad.rect
            && quad.style[1] == 1.0
            && quad.color == theme.status_err.to_array()));
        assert_eq!(
            text_and_color,
            Some(("daemon handshake failed".to_string(), theme.status_err))
        );
    }

    #[test]
    fn worktree_create_outline_tracks_the_available_pointer_action() {
        let (mut state, layout) = make_state_with_agent_row();
        let theme = Theme::dark();
        state.worktree_modal.open();
        let (_, create) = worktree_button_rects(worktree_modal_rect(1200.0, 800.0, 1.0), 1.0);
        for (connection, branch, expected) in [
            (ConnectionState::Connected, "", theme.border_unfocused),
            (
                ConnectionState::Reconnecting,
                "draft",
                theme.border_unfocused,
            ),
            (
                ConnectionState::Connected,
                "draft",
                theme.border_focused.with_alpha(0.32),
            ),
        ] {
            state.connection = connection;
            state.worktree_modal.branch_input = branch.into();
            let (quads, base) =
                collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
            assert!(quads[base as usize..].iter().any(|quad| quad.rect
                == [create.x, create.y, create.width, create.height]
                && quad.style[1] == 1.0
                && quad.color == expected.to_array()));
        }
    }

    #[test]
    fn picker_header_divider_separates_the_heading_from_the_shortcut_hint() {
        let (mut state, layout) = make_state_with_agent_row();
        let theme = Theme::dark();
        let (width, height) = (1000., 700.);
        state.picker.toggle();
        state.picker.offer_focused_replacement(
            state.focused_pane_id().unwrap(),
            state.terminal_navigation(),
            "Reviewer".into(),
        );
        let selected = state.picker.choice_count() - 1;
        state.picker.selected_index = selected;
        let picker = crate::layout::picker::choice_picker_layout(
            width,
            height,
            1.,
            state.picker.choice_count(),
            selected,
            false,
        );
        let (quads, overlay_start) =
            collect_quads(&state, &layout, &theme, width, height, 1., (8., 19.));
        assert!(quads[overlay_start as usize..].iter().any(|quad| {
            quad.rect
                == [
                    picker.modal.x + 1.,
                    picker.title().bottom(),
                    picker.modal.width - 2.,
                    1.,
                ]
                && quad.color == theme.border_unfocused.to_array()
        }));
        let row = picker.choice_rect(selected).unwrap();
        assert!(quads[overlay_start as usize..].iter().any(|quad| {
            quad.rect == [row.x, row.y, row.width, row.height]
                && quad.color == super::selection_background(&theme).to_array()
        }));
    }

    #[test]
    fn collect_quads_renders_worktree_modal_overlay_and_flat_sidebar_statuses() {
        use daedalus_proto::{ExternalStatus, PortMapping, PortSource};

        let (mut state, layout) = make_state_with_agent_row();
        let theme = Theme::dark();

        {
            let ws = state.active_workspace_mut().unwrap();
            ws.slot_index = 1;
            ws.git_branch = Some("feat/auth".to_string());
            ws.bound_ports = vec![
                PortMapping {
                    host_port: 3100,
                    container_port: Some(3000),
                    service: Some("web".to_string()),
                    source: PortSource::Docker,
                },
                PortMapping {
                    host_port: 5532,
                    container_port: Some(5432),
                    service: Some("db".to_string()),
                    source: PortSource::Docker,
                },
            ];
            ws.containers = vec![
                ContainerHealth {
                    name: "app-wt1-web-1".to_string(),
                    service: Some("web".to_string()),
                    state: "running".to_string(),
                    health: Some("healthy".to_string()),
                    ports: vec![3100],
                },
                ContainerHealth {
                    name: "app-wt1-db-1".to_string(),
                    service: Some("db".to_string()),
                    state: "exited".to_string(),
                    health: Some("unhealthy".to_string()),
                    ports: vec![5532],
                },
            ];
            ws.external_statuses = vec![
                ExternalStatus {
                    source: "ignored-oldest".to_string(),
                    level: StatusLevel::Info,
                    label: "old".to_string(),
                    detail: None,
                    updated_at_ms: 1,
                },
                ExternalStatus {
                    source: "phrourion".to_string(),
                    level: StatusLevel::Warn,
                    label: "3 dirty".to_string(),
                    detail: None,
                    updated_at_ms: 2,
                },
                ExternalStatus {
                    source: "cassandra".to_string(),
                    level: StatusLevel::Error,
                    label: "retry".to_string(),
                    detail: None,
                    updated_at_ms: 3,
                },
            ];
        }

        let (quads, base_count) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_count as usize, quads.len());

        let sidebar = layout.sidebar.unwrap();
        let row_rect = sidebar_workspace_rect(sidebar, 0, 1.0);
        let branch_rect = sidebar_branch_badge_rect(row_rect, 1.0);
        let ext_y = row_rect.y + 64.0;

        // Branch metadata uses flat violet text over the workspace surface.
        assert!(!quads.iter().any(|q| {
            q.color == theme.bg_window.to_array()
                && (q.rect[0] - branch_rect.x).abs() < 1e-3
                && (q.rect[1] - branch_rect.y).abs() < 1e-3
                && q.style[1] == 0.0
        }));

        for color in [theme.border_focused, theme.status_busy, theme.status_err] {
            assert!(!quads.iter().any(|q| {
                q.color == color.with_alpha(0.65).to_array() && (q.rect[1] - ext_y).abs() < 1e-3
            }));
        }

        // Opening the worktree modal appends overlay quads strictly after base_quad_count
        state.worktree_modal.open();
        state.worktree_modal.branch_input = "feat/isolation".to_string();
        let (quads_with_modal, base_count_modal) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_count_modal, base_count);
        assert!(quads_with_modal.len() > base_count_modal as usize);

        let modal = worktree_modal_rect(1200.0, 800.0, 1.0);
        // Terminal glyphs behind the dialog must not bleed through its labels.
        assert!(
            quads_with_modal[base_count_modal as usize..]
                .iter()
                .any(|q| q.rect == [modal.x, modal.y, modal.width, modal.height]
                    && q.color == theme.picker_bg.with_alpha(1.0).to_array())
        );
        let input = worktree_input_rect(modal, 1.0);
        assert!((modal.x + modal.width * 0.5 - 600.0).abs() < 1e-3);
        assert!((modal.y + modal.height * 0.5 - 400.0).abs() < 1e-3);
        assert!(input.x > modal.x && input.right() < modal.right());
        assert!(input.y > modal.y && input.bottom() < modal.bottom());

        assert!(
            quads_with_modal[base_count_modal as usize..]
                .iter()
                .any(|q| {
                    q.color == theme.bg_window.to_array()
                        && (q.rect[0] - input.x).abs() < 1e-3
                        && (q.rect[1] - input.y).abs() < 1e-3
                        && (q.rect[2] - input.width).abs() < 1e-3
                        && (q.rect[3] - input.height).abs() < 1e-3
                })
        );

        let overlay = &quads_with_modal[base_count_modal as usize..];
        assert_control_frame(overlay, input, theme.border_unfocused);
        assert!(has_focus_underline(overlay, input, &theme));

        // Verify port & docker formatting helpers
        let ws = state.active_workspace().unwrap();
        let cards = SidebarCards::new(&state, sidebar, 1., &theme, None);
        assert!(cards.cards[0].status.ends_with("· 2 ports"));
        assert_eq!(
            format_docker_health(&ws.containers),
            Some(("1/2 up !".to_string(), false))
        );
    }

    #[test]
    fn collect_quads_renders_search_match_highlights_and_overlay_bar() {
        use crate::state::SearchState;
        use daedalus_proto::SearchMatch;

        let (mut state, layout) = make_state_with_agent_row();
        let pane_id = state.pane_id_for_role(PaneRole::Agent).unwrap();
        let theme = Theme::from_preset(crate::theme::ThemeName::SolarizedLight);

        let pane = state.panes.get_mut(&pane_id).unwrap();
        for cell in &mut pane.viewport_rows[0].cells {
            cell.bg = Color::Default;
        }
        let mut second_row = pane.viewport_rows[0].clone();
        second_row.abs_row = 93;
        second_row.row_index = 1;
        pane.viewport_rows.push(second_row);

        let mut hits: Vec<SearchMatch> = (100..2097)
            .map(|abs_row| SearchMatch {
                continuations: Vec::new(),
                abs_row,
                start_col: 0,
                end_col: 1,
            })
            .collect();
        // Provide matches out of screen order so grouping must preserve the original active index.
        hits.extend([
            SearchMatch {
                continuations: Vec::new(),
                abs_row: 93,
                start_col: 0,
                end_col: 2,
            },
            SearchMatch {
                continuations: Vec::new(),
                abs_row: 0,
                start_col: 2,
                end_col: 3,
            },
            SearchMatch {
                continuations: Vec::new(),
                abs_row: 0,
                start_col: 0,
                end_col: 1,
            },
        ]);
        let mut search = SearchState::new(pane_id);
        search.query = "ab".to_string();
        search.set_results(0, hits);
        search.current_index = 1997;
        state.search = Some(search);

        let (quads, base_count) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));

        // Base quads contain active + inactive match highlights plus pane background in light theme
        let active_fill = theme.terminal_match_fill(true).to_array();
        let inactive_fill = theme.terminal_match_fill(false).to_array();
        let vp = layout.pane(PaneRole::Agent).unwrap().viewport;
        let fills: Vec<_> = quads[..base_count as usize]
            .iter()
            .filter(|q| q.color == active_fill || q.color == inactive_fill)
            .map(|q| (q.rect, q.color))
            .collect();
        assert_eq!(
            fills,
            vec![
                ([vp.x + 16.0, vp.y, 8.0, 19.0], inactive_fill),
                ([vp.x, vp.y, 8.0, 19.0], inactive_fill),
                ([vp.x, vp.y + 19.0, 16.0, 19.0], active_fill),
            ]
        );
        assert!(quads[..base_count as usize].iter().any(|quad| {
            quad.color == theme.status_busy.to_array()
                && quad.rect[0] == vp.x + 16.
                && quad.rect[1] > vp.y + 16.
                && quad.rect[1] < vp.y + 19.
                && quad.rect[2] == 8.
        }));
        assert!(
            quads[..base_count as usize]
                .iter()
                .any(|q| q.color == theme.bg_pane.to_array())
        );

        // An opaque search surface keeps terminal text from showing through the query.
        let bar = search_bar_rect(layout.pane(PaneRole::Agent).unwrap(), 1.0);
        assert!(quads[base_count as usize..].iter().any(|q| {
            q.color == theme.picker_bg.with_alpha(1.0).to_array()
                && (q.rect[0] - bar.x).abs() < 1e-3
                && (q.rect[1] - bar.y).abs() < 1e-3
        }));
        let query = crate::layout::overlays::search_query_rect(bar);
        assert!(has_focus_underline(
            &quads[base_count as usize..],
            query,
            &theme
        ));
    }

    #[test]
    fn collect_quads_highlights_every_span_of_one_logical_find_result() {
        use crate::state::SearchState;
        use daedalus_proto::{SearchMatch, SearchSpan};

        let (mut state, layout) = make_state_with_agent_row();
        let pane_id = state.pane_id_for_role(PaneRole::Agent).unwrap();
        let pane = state.panes.get_mut(&pane_id).unwrap();
        for cell in &mut pane.viewport_rows[0].cells {
            cell.bg = Color::Default;
        }
        let mut continuation = pane.viewport_rows[0].clone();
        continuation.abs_row = 4;
        continuation.row_index = 1;
        pane.viewport_rows.push(continuation);
        let mut search = SearchState::new(pane_id);
        search.query = "wrapped".into();
        search.set_results(
            0,
            vec![SearchMatch {
                abs_row: 0,
                start_col: 2,
                end_col: 4,
                continuations: vec![SearchSpan {
                    abs_row: 4,
                    start_col: 0,
                    end_col: 2,
                }],
            }],
        );
        assert_eq!(search.display_counter(), (1, 1));
        state.search = Some(search);
        let theme = Theme::dark();
        let (quads, base) = collect_quads(&state, &layout, &theme, 1200., 800., 1., (8., 19.));
        let active_fill = theme.terminal_match_fill(true).to_array();
        let fills: Vec<_> = quads[..base as usize]
            .iter()
            .filter(|quad| quad.color == active_fill)
            .map(|quad| quad.rect)
            .collect();
        let vp = layout.pane(PaneRole::Agent).unwrap().viewport;
        assert_eq!(
            fills,
            [[vp.x + 16., vp.y, 16., 19.], [vp.x, vp.y + 19., 16., 19.]]
        );

        state.panes.get_mut(&pane_id).unwrap().viewport_rows[1].cells[0].bg =
            Color::Rgb(100, 100, 100);
        let (quads, base) = collect_quads(&state, &layout, &theme, 1200., 800., 1., (8., 19.));
        let fills: Vec<_> = quads[..base as usize]
            .iter()
            .filter(|quad| quad.color == active_fill)
            .map(|quad| quad.rect)
            .collect();
        assert_eq!(fills, [[vp.x + 16., vp.y, 16., 19.]]);
        assert!(quads[..base as usize].iter().any(|quad| {
            quad.color == theme.status_busy.to_array() && quad.rect[0..3] == [vp.x, vp.y + 19., 16.]
        }));
    }

    #[test]
    fn agent_state_git_status_and_external_source_tag_helpers() {
        let theme = Theme::dark();
        assert_eq!(
            agent_state_badge(AgentState::WaitingForApproval, &theme),
            ("Approval", theme.status_busy)
        );
        assert_eq!(
            agent_state_badge(AgentState::Thinking, &theme),
            ("Thinking", theme.border_focused)
        );
        assert_eq!(
            agent_state_badge(AgentState::Idle, &theme),
            ("Idle", theme.status_ok)
        );
        assert_eq!(
            agent_state_badge(AgentState::Error, &theme),
            ("Error", theme.status_err)
        );

        assert_eq!(format_external_source_tag("phrourion"), "[PHR]");
        assert_eq!(format_external_source_tag("Phrourion"), "[PHR]");
        assert_eq!(format_external_source_tag("cassandra"), "[CAS]");
        assert_eq!(format_external_source_tag("custom-ci"), "[CUS]");
        assert_eq!(format_external_source_tag("ci"), "[CI]");
        assert_eq!(format_external_source_tag("  "), "[EXT]");

        assert_eq!(
            format_git_status_suffix(&GitWorkspaceStatus {
                is_worktree: true,
                dirty: true,
                ahead: 2,
                behind: 1,
            }),
            "* ↑2 ↓1"
        );
        assert_eq!(
            format_git_status_suffix(&GitWorkspaceStatus {
                is_worktree: false,
                dirty: false,
                ahead: 3,
                behind: 0,
            }),
            "↑3"
        );
        assert_eq!(format_git_status_suffix(&GitWorkspaceStatus::default()), "");
    }

    #[test]
    fn duplicate_workspace_cards_reserve_a_location_line_below_existing_controls() {
        let (mut state, _) = make_state_with_agent_row();
        state.workspaces[0].name = "API".into();
        state.workspaces[0].root_dir = "/fixture/frontend/api".into();
        let mut other = state.workspaces[0].clone();
        other.id = WorkspaceId::new();
        other.root_dir = "/fixture/backend/api".into();
        other.panes.clear();
        let mut same_location = other.clone();
        same_location.id = WorkspaceId::new();
        state.workspaces.extend([other, same_location]);
        let sidebar = Rect::new(0., 0., 240., 700.);
        let theme = Theme::dark();
        let cards = SidebarCards::new(&state, sidebar, 1., &theme, None);
        let card = &cards.cards[0];
        let (bounds, folder) = card.location.as_ref().unwrap();
        assert_eq!(folder, "frontend/api");
        assert_eq!(card.rect.height, 80.);
        let close = crate::layout::sidebar_workspace_close_rect(card.rect, 1.);
        assert!(close.bottom() < bounds.y && bounds.bottom() <= card.rect.bottom());
        let other_id = &cards.cards[1].location.as_ref().unwrap().1;
        let same_location_id = &cards.cards[2].location.as_ref().unwrap().1;
        assert!(other_id.starts_with('#') && same_location_id.starts_with('#'));
        assert_ne!(other_id, same_location_id);
        let compact_sidebar = Rect::new(0., 0., 240., 125.);
        let compact = SidebarCards::new(&state, compact_sidebar, 1., &theme, None);
        let card = &compact.cards[0];
        assert!(card.location.is_none());
        assert!(
            card.condensed_title
                .as_deref()
                .is_some_and(|title| title.starts_with('#') && title.ends_with(" · API"))
        );
    }

    #[test]
    fn sidebar_observations_and_activity_have_separate_dividers() {
        let (state, layout) = make_state_with_agent_row();
        let sidebar = layout.sidebar.unwrap();
        let theme = Theme::dark();
        let cards = SidebarCards::new(&state, sidebar, 1., &theme, None);
        let actions_bottom = cards.list.new_worktree.bottom();
        let mut quads = Vec::new();
        collect_sidebar_quads(&mut quads, &state, sidebar, &theme, 1., 1., &cards);

        for (inset, top) in [(0., actions_bottom + 3.), (10., actions_bottom + 45.)] {
            let divider = [sidebar.x + inset, top, sidebar.width - 2. * inset - 1., 1.];
            assert!(quads.iter().any(|quad| {
                quad.rect == divider && quad.color == theme.border_unfocused.to_array()
            }));
        }

        let short_sidebar = Rect::new(
            sidebar.x,
            sidebar.y,
            sidebar.width,
            actions_bottom - sidebar.y + 44.,
        );
        let sections = sidebar::SidebarSections::new(
            state.active_workspace().unwrap(),
            short_sidebar,
            actions_bottom,
            1,
            1.,
        );
        assert_eq!(sections.services_top, None);
        assert_eq!(sections.recap_top, Some(actions_bottom + 10.));
        assert_eq!(sections.divider, Some(actions_bottom + 3.));
        assert_eq!(sections.recap_divider, None);

        let workspace = state.active_workspace().unwrap();
        let sidebar_with_four_activity_lines = Rect {
            height: actions_bottom - sidebar.y + 84.,
            ..sidebar
        };
        let sections = sidebar::SidebarSections::new(
            workspace,
            sidebar_with_four_activity_lines,
            actions_bottom,
            3,
            1.,
        );
        assert_eq!(sections.services_top, None);
        assert_eq!(sections.recap_top, Some(actions_bottom + 10.));
    }

    #[test]
    fn collect_quads_renders_agent_rail_and_close_workspace_modal() {
        let (mut state, layout) = make_state_with_agent_row();
        let theme = Theme::dark();
        let ws_id = state.active_workspace_id.unwrap();
        let agent_id = state.pane_id_for_role(PaneRole::Agent).unwrap();
        state.apply_agent_state(ws_id, agent_id, AgentState::WaitingForApproval);
        {
            let ws = state.active_workspace_mut().unwrap();
            ws.slot_index = 1;
            ws.compose_project_name = Some("daedalus-wt1".to_string());
            ws.git_branch = Some("feat/agent-badges".to_string());
            ws.git_status = Some(GitWorkspaceStatus {
                is_worktree: true,
                dirty: true,
                ahead: 1,
                behind: 0,
            });
        }

        let (quads, base_count) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_count as usize, quads.len());

        let cards = SidebarCards::new(&state, layout.sidebar.unwrap(), 1.0, &theme, None);
        let sidebar = cards.cards[0].rect;
        assert_eq!(cards.cards[0].status, "Needs reply");
        assert!(quads.iter().any(
            |quad| quad.rect == [sidebar.x + 29., sidebar.y + 48., 6., 6.]
                && quad.color == theme.status_busy.to_array()
        ));
        assert!(quads.iter().any(|quad| quad.rect
            == [sidebar.x, sidebar.y, sidebar.width, sidebar.height]
            && quad.color == Rgba::from_rgb_u8(0x16, 0x2b, 0x23).to_array()
            && quad.style[1] == 0.0));
        let header_status =
            pane_agent_status_rect(layout.pane(PaneRole::Agent).unwrap(), "Approval", 1.0).unwrap();
        let mut wrapped = *layout.pane(PaneRole::Agent).unwrap();
        wrapped.header.width = 120.;
        wrapped.header.height = 60.;
        wrapped.action_pill = Some(Rect::new(
            wrapped.header.x + 42.,
            wrapped.header.y + 35.,
            72.,
            20.,
        ));
        let badge = pane_agent_status_rect(&wrapped, "Approval", 1.).unwrap();
        assert_eq!(badge.right(), wrapped.header.right() - 6.);
        assert!(!quads.iter().any(|quad| quad.rect
            == [
                header_status.x,
                header_status.y,
                header_status.width,
                header_status.height
            ]));

        // Open close modal with worktree + dirty + remove_worktree enabled
        assert!(state.open_close_modal_for_workspace(ws_id));
        state.close_modal.toggle_worktree();
        let (quads_modal, base_modal) =
            collect_quads(&state, &layout, &theme, 1200.0, 800.0, 1.0, (8.0, 19.0));
        assert_eq!(base_modal, base_count);
        assert!(quads_modal.len() > base_modal as usize);

        let modal = close_workspace_modal_rect(1200.0, 800.0, 1.0);
        let warning = close_modal_dirty_banner_rect(modal, 1.0);
        assert!(quads_modal.iter().any(|quad| quad.rect
            == [warning.x, warning.y, warning.width, warning.height]
            && quad.color == theme.status_busy.with_alpha(0.02).to_array()));
        assert!(quads_modal.iter().any(|quad| quad.rect
            == [warning.x, warning.y, 2., warning.height]
            && quad.color == theme.status_busy.to_array()));
        let compose = close_modal_compose_rect(modal, &state.close_modal, 1.0);
        let worktree = close_modal_worktree_rect(modal, &state.close_modal, 1.0).unwrap();
        let force = close_modal_force_rect(modal, &state.close_modal, 1.0).unwrap();
        let cancel = close_modal_cancel_rect(modal, 1.0);
        let confirm = close_modal_confirm_rect(modal, 1.0);

        for r in [compose, worktree, force, cancel, confirm] {
            assert!(r.x >= modal.x && r.right() <= modal.right());
            assert!(r.y >= modal.y && r.bottom() <= modal.bottom());
        }
        assert!(compose.bottom() <= worktree.y);
        assert!(worktree.bottom() <= force.y);
        assert!(force.bottom() <= cancel.y);
        assert!(cancel.right() <= confirm.x);
    }

    #[test]
    fn settings_rail_uses_an_underline_for_keyboard_focus() {
        use crate::settings::{Control, SettingsAction};
        use winit::keyboard::{Key, ModifiersState, NamedKey};

        let (mut state, layout) = make_state_with_agent_row();
        let theme = Theme::dark();
        let (width, height) = (1200., 800.);
        state.settings.begin(vec![]);
        let modal = state.settings.modal_rect(width, height, 1.);
        assert!(state.settings.layout(modal, 1.).rail.is_some());
        let (_, diagnostics) = state
            .settings
            .controls(modal)
            .find(|(control, _)| *control == Control::DiagnosticsPage)
            .unwrap();
        let (x, y) = (diagnostics.x + 5., diagnostics.y + 5.);
        let border_is_visible = |state: &AppState| {
            let (quads, base) = collect_quads(state, &layout, &theme, width, height, 1., (8., 19.));
            quads[base as usize..].iter().any(|quad| {
                quad.rect
                    == [
                        diagnostics.x,
                        diagnostics.y,
                        diagnostics.width,
                        diagnostics.height,
                    ]
                    && quad.color == theme.text_muted.to_array()
                    && quad.style[1] > 0.
            })
        };
        let underline_is_visible = |state: &AppState| {
            let (quads, base) = collect_quads(state, &layout, &theme, width, height, 1., (8., 19.));
            quads[base as usize..].iter().any(|quad| {
                quad.rect == [diagnostics.x + 10., diagnostics.bottom() - 4., 12., 1.]
                    && quad.color == theme.text_muted.to_array()
            })
        };
        assert!(matches!(
            state.settings.click(x, y, width, height, 1.),
            SettingsAction::RefreshDiagnostics
        ));
        assert!(state.settings.page_selected(Control::DiagnosticsPage));
        assert!(!border_is_visible(&state));
        assert!(!underline_is_visible(&state));
        state
            .settings
            .key(&Key::Named(NamedKey::Tab), ModifiersState::empty());
        state
            .settings
            .key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
        assert_eq!(state.settings.focus, Control::DiagnosticsPage);
        assert!(!border_is_visible(&state));
        assert!(underline_is_visible(&state));
        state.settings.click(x, y, width, height, 1.);
        assert!(!underline_is_visible(&state));
    }

    #[test]
    fn agent_board_focus_keeps_the_button_border_and_adds_an_underline() {
        use crate::agent_board::Action;

        let (mut state, mut layout) = make_state_with_agent_row();
        let theme = Theme::dark();
        let (width, height) = (1200., 800.);
        state.agent_board.workspace = state.active_workspace_id;
        state.agent_board.supported = true;
        state.agent_board.snapshot = Some(Default::default());
        state.agent_board.focused = Some(Action::CheckBoard);
        let board = crate::agent_board::layout(&state, Rect::new(0., 0., width, height), 1.);
        let refresh = board
            .items
            .iter()
            .find(|item| item.action == Some(Action::CheckBoard))
            .unwrap()
            .rect;
        layout.agent_board = Some(board);
        let (quads, _) = collect_quads(&state, &layout, &theme, width, height, 1., (8., 19.));
        let edges: Vec<_> = quads
            .iter()
            .filter(|quad| {
                quad.rect == [refresh.x, refresh.y, refresh.width, refresh.height]
                    && quad.style[1] > 0.
            })
            .map(|quad| quad.color)
            .collect();
        assert_eq!(edges, [theme.border_unfocused.to_array()]);
        assert!(quads.iter().any(|quad| {
            quad.rect
                == [
                    refresh.x + 8.,
                    refresh.bottom() - 1.,
                    refresh.width - 16.,
                    1.,
                ]
                && quad.color == theme.text_muted.to_array()
        }));
    }

    #[test]
    fn terminal_close_focus_keeps_button_edges_and_moves_the_underline() {
        let (mut state, layout) = make_state_with_agent_row();
        state
            .terminal_close_modal
            .open(state.focused_pane_id().unwrap());
        let theme = Theme::dark();
        let (_, buttons) = crate::layout::overlays::confirmation_rects(1200., 800., 1.);
        for confirm in [false, true] {
            state.terminal_close_modal.confirm_focused = confirm;
            let (quads, base) = collect_quads(&state, &layout, &theme, 1200., 800., 1., (8., 19.));
            for (index, rect) in buttons.into_iter().enumerate() {
                assert_control_frame(&quads[base as usize..], rect, theme.border_unfocused);
                assert_eq!(
                    has_focus_underline(&quads[base as usize..], rect, &theme),
                    index == usize::from(confirm)
                );
            }
        }
    }

    fn assert_control_frame(quads: &[QuadInstance], rect: Rect, color: Rgba) {
        let edges: Vec<_> = quads
            .iter()
            .filter(|quad| {
                quad.rect == [rect.x, rect.y, rect.width, rect.height] && quad.style[1] > 0.
            })
            .map(|quad| quad.color)
            .collect();
        assert_eq!(edges, [color.to_array()], "control frame at {rect:?}");
    }

    fn has_focus_underline(quads: &[QuadInstance], rect: Rect, theme: &Theme) -> bool {
        let inset = 8_f32.min(rect.width * 0.25);
        quads.iter().any(|quad| {
            quad.rect
                == [
                    rect.x + inset,
                    rect.bottom() - 1.,
                    rect.width - 2. * inset,
                    1.,
                ]
                && quad.style[1] == 0.
                && quad.color == theme.text_muted.to_array()
        })
    }

    #[test]
    fn narrow_find_paints_focus_on_its_close_button_with_the_workspaces_open() {
        use crate::layout::overlays::{search_close_rect, search_query_rect};
        use crate::state::SearchControl;

        let (mut state, _) = make_state_with_agent_row();
        state.toggle_search(state.focused_pane_id().unwrap());
        state.search.as_mut().unwrap().cycle_control(true);
        assert_eq!(
            state.search.as_ref().unwrap().focused_control(),
            SearchControl::Close
        );
        let layout = compute_layout(&LayoutInput {
            window_w: 320.,
            window_h: 500.,
            scale_factor: 1.,
            cell_w: 8.,
            cell_h: 19.,
            sidebar_override: Some(true),
            has_top_banner: false,
            zoomed: true,
            focused_role: state.focused_role,
            runner_has_failure: false,
        });
        let bar = layout.terminal_search_bar(&state, 1.).unwrap();
        let close = search_close_rect(bar);
        assert!(close.width >= 24. && close.height >= 24.);
        let theme = Theme::dark();
        let (quads, base) = collect_quads(&state, &layout, &theme, 320., 500., 1., (8., 19.));
        assert!(has_focus_underline(&quads[base as usize..], close, &theme));
        assert!(!has_focus_underline(
            &quads[base as usize..],
            search_query_rect(bar),
            &theme
        ));
    }

    #[test]
    fn cargo_bar_and_split_handles_have_visible_surfaces_in_both_layouts() {
        let (state, _) = make_state_with_agent_row();
        let theme = Theme::dark();
        for width in [450., 1200.] {
            let mut layout = compute_layout(&LayoutInput {
                window_w: width,
                window_h: 766.,
                scale_factor: 1.,
                cell_w: 8.,
                cell_h: 19.,
                sidebar_override: None,
                has_top_banner: false,
                zoomed: false,
                focused_role: PaneRole::Agent,
                runner_has_failure: false,
            });
            layout.cargo_bar = Some(Rect::new(0., 766., width, 34.));
            layout.enable_layout_button(1.);
            let (quads, _) = collect_quads(&state, &layout, &theme, width, 800., 1., (8., 19.));
            for (_, rect) in layout.cargo_buttons(1.) {
                assert!(quads.iter().any(|quad| quad.rect
                    == [rect.x, rect.y, rect.width, rect.height]
                    && quad.color == theme.bg_sidebar.to_array()));
            }
            let grips: Vec<_> = quads
                .iter()
                .filter(|quad| {
                    quad.color == theme.text_muted.to_array()
                        && matches!((quad.rect[2], quad.rect[3]), (24., 2.) | (2., 24.))
                })
                .collect();
            assert_eq!(grips.len(), 2);
            assert_eq!(grips.iter().all(|grip| grip.rect[3] == 2.), layout.stacked);
        }
    }

    #[test]
    fn setup_forms_keep_control_frames_and_underline_keyboard_focus() {
        let (mut state, layout) = make_state_with_agent_row();
        let (w, h) = (1200., 800.);
        let theme = Theme::dark();
        let assert_focus = |state: &AppState, controls: Vec<(bool, Rect, Rgba)>| {
            let (quads, base) = collect_quads(state, &layout, &theme, w, h, 1., (8., 19.));
            assert!(controls.iter().any(|(focused, ..)| *focused));
            for (focused, rect, idle) in controls {
                let overlay = &quads[base as usize..];
                assert_control_frame(overlay, rect, idle);
                assert_eq!(has_focus_underline(overlay, rect, &theme), focused);
            }
        };
        state.workspace_form.begin(std::path::Path::new("/repo"));
        state.workspace_form.focus = crate::workspace_form::Control::Folder;
        assert_focus(
            &state,
            state
                .workspace_form
                .controls(state.workspace_form.modal_rect(w, h, 1.))
                .into_iter()
                .map(|(c, r)| (c == state.workspace_form.focus, r, theme.border_unfocused))
                .collect(),
        );
        state.workspace_form.open = false;
        state.setup_review.begin(
            "demo".into(),
            "/repo".into(),
            daedalus_proto::SetupInspection {
                commands: vec![],
                available: vec!["sh".into()],
                host: "local".into(),
                platform: "linux".into(),
                dependency_install: None,
            },
        );
        state
            .setup_review
            .activate(crate::setup_review::Control::Details);
        state
            .setup_review
            .set_focus(crate::setup_review::Control::Command(1));
        use crate::layout::overlays::modal_choice_box;
        use crate::setup_review::Control as ReviewControl;
        let review = &state.setup_review;
        let form = review.layout(crate::setup_review::modal_rect(w, h, 1.), 1.);
        assert_focus(
            &state,
            form.controls
                .iter()
                .copied()
                .filter(|(control, _)| {
                    !matches!(control, ReviewControl::Launch(_))
                        && (*control != ReviewControl::Tool || review.enabled(*control))
                })
                .filter(|&(control, rect)| form.visible_control(control, rect) == Some(rect))
                .map(|(control, rect)| (control == review.focus, rect, theme.border_unfocused))
                .collect(),
        );
        let (_, open) = form
            .controls
            .iter()
            .copied()
            .find(|(control, _)| *control == ReviewControl::Open)
            .unwrap();
        let (quads, base) = collect_quads(&state, &layout, &theme, w, h, 1., (8., 19.));
        let overlay = &quads[base as usize..];
        for &(control, rect) in &form.controls {
            let ReviewControl::Launch(index) = control else {
                continue;
            };
            let edge = if !review.starts_on_open(index) {
                theme.border_unfocused
            } else if review.enabled(control) {
                theme.border_focused
            } else {
                theme.text_muted
            };
            assert_control_frame(overlay, modal_choice_box(rect, form.body_unit), edge);
            assert!(
                !overlay
                    .iter()
                    .any(|quad| quad.rect == [rect.x, rect.y, rect.width, rect.height])
            );
        }
        assert!(
            quads[base as usize..]
                .iter()
                .any(|q| q.rect == [open.x, open.y, open.width, open.height]
                    && q.style[1] == 0.
                    && q.color == selection_background(&theme).to_array())
        );
        state.setup_review.open = false;
        state.settings.begin(vec![]);
        state.settings.activate(crate::settings::Control::Claude);
        state
            .settings
            .set_focus(crate::settings::Control::Executable);
        use crate::settings::Control::{CloseSettings, LaunchAfterSaving};
        let settings_rect = state.settings.modal_rect(w, h, 1.);
        assert_focus(
            &state,
            state
                .settings
                .controls(settings_rect)
                .filter(|(c, _)| {
                    !c.is_settings_navigation()
                        && c.settings_scope_heading().is_none()
                        && !matches!(c, CloseSettings | LaunchAfterSaving)
                })
                .map(|(c, r)| {
                    let idle = if c.primary() && state.settings.enabled(c) {
                        theme.border_focused.with_alpha(0.42)
                    } else {
                        theme.border_unfocused.with_alpha(0.7)
                    };
                    (c == state.settings.focus, r, idle)
                })
                .collect(),
        );
        let (_, launch) = state
            .settings
            .controls(settings_rect)
            .find(|(control, _)| *control == LaunchAfterSaving)
            .unwrap();
        let square = crate::layout::overlays::modal_choice_box(launch, 1.);
        for checked in [false, true] {
            if checked {
                state.settings.activate(LaunchAfterSaving);
            }
            let (quads, base) = collect_quads(&state, &layout, &theme, w, h, 1., (8., 19.));
            let overlay = &quads[base as usize..];
            let edge = if checked {
                theme.border_focused
            } else {
                theme.border_unfocused
            };
            assert_control_frame(overlay, square, edge);
            assert_eq!(has_focus_underline(overlay, launch, &theme), checked);
            let ring = [
                square.x - 2.,
                square.y - 2.,
                square.width + 4.,
                square.height + 4.,
            ];
            assert!(!overlay.iter().any(|q| q.rect == ring && q.style[1] > 0.));
        }
        let (_, close) = state
            .settings
            .controls(settings_rect)
            .find(|(control, _)| *control == CloseSettings)
            .unwrap();
        for focused in [false, true] {
            if focused {
                state.settings.set_focus(CloseSettings);
            }
            let (quads, base) = collect_quads(&state, &layout, &theme, w, h, 1., (8., 19.));
            let quads = &quads[base as usize..];
            assert!(
                !quads
                    .iter()
                    .any(|quad| { quad.rect == [close.x, close.y, close.width, close.height] })
            );
            let scale = state.settings.layout(settings_rect, 1.).unit;
            let underline = [
                close.x + (close.width - 10. * scale) * 0.5,
                close.y + close.height * 0.5 + 9. * scale,
                10. * scale,
                scale,
            ];
            assert_eq!(
                quads.iter().any(|quad| {
                    quad.rect == underline && quad.color == theme.text_primary.to_array()
                }),
                focused
            );
        }
    }
}
