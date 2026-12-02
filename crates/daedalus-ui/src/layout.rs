pub mod footer;
pub mod overlays;

use crate::sidebar_content::{SidebarContent, SidebarRow};
use daedalus_proto::{PaneId, PaneRole, WorkspaceId};

pub const SIDEBAR_LOGICAL_WIDTH: f32 = 240.0;
pub const CARGO_BAR_LOGICAL_HEIGHT: f32 = 34.;
pub const WIDGET_BUTTON_MIN_LOGICAL_WIDTH: f32 = daedalus_proto::workbench::MIN_WIDGET_WIDTH as f32;
pub const WIDGET_BUTTON_GAP_LOGICAL: f32 = 5.;
pub const HEADER_LOGICAL_HEIGHT: f32 = 26.0;
const FOCUSED_HEADER_LOGICAL_HEIGHT: f32 = 34.0;
const TAB_LABEL_PADDING: f32 = 10.0;
const TAB_CLOSE_LOGICAL_WIDTH: f32 = 28.0;
pub const BANNER_LOGICAL_HEIGHT: f32 = 24.0;
pub const PERSISTENCE_NOTICE_LINE_HEIGHT: f32 = 18.;
pub const PERSISTENCE_NOTICE_HORIZONTAL_INSET: f32 = 12.;
pub const PERSISTENCE_NOTICE_VERTICAL_INSET: f32 = 3.;
pub const VIEWPORT_LOGICAL_PAD: f32 = 6.0;
pub const AGENT_WIDTH_RATIO: f32 = 0.55;
// Below this width the right column cannot comfortably fit the Runner title and action.
const MIN_SPLIT_CANVAS_LOGICAL_WIDTH: f32 = 560.0;

pub const SIDEBAR_HEADER_LOGICAL_HEIGHT: f32 = 32.0;
pub const SIDEBAR_ROW_LOGICAL_HEIGHT: f32 = 64.0;
pub const SIDEBAR_ROW_LOGICAL_GAP: f32 = 4.0;
pub const SIDEBAR_PAD_LOGICAL: f32 = 6.0;
pub const SIDEBAR_NEW_BTN_LOGICAL_HEIGHT: f32 = 24.0;

const AGENT_PILL_LOGICAL_WIDTH: f32 = 116.0;
const RUNNER_PILL_LOGICAL_WIDTH: f32 = 176.0;
const PILL_MARGIN_X_LOGICAL: f32 = 6.0;
const PILL_MARGIN_Y_LOGICAL: f32 = 3.0;

/// Axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn area(&self) -> f32 {
        self.width.max(0.0) * self.height.max(0.0)
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()) - x;
        let height = self.bottom().min(other.bottom()) - y;
        (width > 0. && height > 0.).then(|| Self::new(x, y, width, height))
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && px >= self.x
            && px < self.x + self.width
            && py >= self.y
            && py < self.y + self.height
    }
}

/// A sub-rectangle expressed as fractions of its parent's width and height.
pub fn relative_rect(parent: Rect, x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(
        parent.x + parent.width * x,
        parent.y + parent.height * y,
        parent.width * width,
        parent.height * height,
    )
}

pub(crate) const MODAL_HEADER_HEIGHT: f32 = 38.;
pub(crate) const BUTTON_HEIGHT: f32 = 29.;
pub(crate) const FIELD_HEIGHT: f32 = 34.;

pub(crate) fn button_in(slot: Rect, scale: f32) -> Rect {
    control_in(slot, BUTTON_HEIGHT * scale)
}

pub(crate) fn field_in(slot: Rect, scale: f32) -> Rect {
    control_in(slot, FIELD_HEIGHT * scale)
}

fn control_in(slot: Rect, height: f32) -> Rect {
    let height = slot.height.min(height);
    Rect {
        y: slot.y + (slot.height - height) / 2.,
        height,
        ..slot
    }
}

pub(crate) const SCROLLBAR_GUTTER: f32 = 10.;

pub(crate) fn vertical_scrollbar(
    viewport: Rect,
    scale: f32,
    content_height: f32,
    fraction: f32,
) -> (Rect, Rect) {
    let track = Rect::new(
        viewport.right() - 5. * scale,
        viewport.y,
        3. * scale,
        viewport.height,
    );
    let height = (track.height * viewport.height / content_height)
        .clamp((18. * scale).min(track.height), track.height);
    let y = track.y + (track.height - height) * fraction;
    (track, Rect::new(track.x, y, track.width, height))
}

/// Physical-pixel layout metrics derived from a window's HiDPI `scale_factor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub scale_factor: f32,
    pub sidebar_width: f32,
    pub header_height: f32,
    pub banner_height: f32,
    pub viewport_pad: f32,
    pub sidebar_header_height: f32,
    pub sidebar_row_height: f32,
    pub sidebar_row_gap: f32,
    pub sidebar_pad: f32,
    pub sidebar_new_btn_height: f32,
}

impl LayoutMetrics {
    pub fn for_scale(scale_factor: f32) -> Self {
        let s = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        Self {
            scale_factor: s,
            sidebar_width: SIDEBAR_LOGICAL_WIDTH * s,
            header_height: HEADER_LOGICAL_HEIGHT * s,
            banner_height: BANNER_LOGICAL_HEIGHT * s,
            viewport_pad: VIEWPORT_LOGICAL_PAD * s,
            sidebar_header_height: SIDEBAR_HEADER_LOGICAL_HEIGHT * s,
            sidebar_row_height: SIDEBAR_ROW_LOGICAL_HEIGHT * s,
            sidebar_row_gap: SIDEBAR_ROW_LOGICAL_GAP * s,
            sidebar_pad: SIDEBAR_PAD_LOGICAL * s,
            sidebar_new_btn_height: SIDEBAR_NEW_BTN_LOGICAL_HEIGHT * s,
        }
    }
}

/// Geometry and terminal cell dimensions for a single semantic pane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneRect {
    pub role: PaneRole,
    pub outer: Rect,
    pub header: Rect,
    pub viewport: Rect,
    pub terminal_footer: Option<Rect>,
    pub has_split_tabs: bool,
    pub action_pill: Option<Rect>,
    pub terminal_tools_bounds: Option<Rect>,
    pub cols: u16,
    pub rows: u16,
}

impl PaneRect {
    pub fn reserve_terminal_footer(&mut self, scale: f32, cell: (f32, f32)) {
        let height = 26. * scale;
        if self.outer.width < 80. * scale || self.viewport.height < height + 2. * cell.1 {
            return;
        }
        self.terminal_footer = Some(Rect::new(
            self.outer.x,
            self.outer.bottom() - height,
            self.outer.width,
            height,
        ));
        self.viewport.height -= height;
        (self.cols, self.rows) = cell_grid_size(self.viewport, cell.0, cell.1);
    }

    /// The tab row shares horizontal space with an inline action. A wrapped action
    /// sits below this row and leaves its full width available for navigation.
    pub fn tab_strip(&self, scale: f32) -> Rect {
        let mut strip = self.header;
        strip.height = strip.height.min(FOCUSED_HEADER_LOGICAL_HEIGHT * scale);
        if let Some(pill) = self.action_pill
            && pill.y < strip.bottom()
        {
            strip.width = (pill.x - strip.x).max(0.);
        }
        if let Some(tools) = self.terminal_tools_bounds {
            strip.width = (tools.x - strip.x).max(0.);
        }
        strip
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalTool {
    Find,
    Older,
    Live,
    Actions,
    TakeSize,
}

impl TerminalTool {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Find => "Find",
            Self::Older => "Older output",
            Self::Live => "Live output",
            Self::Actions => "Terminal actions",
            Self::TakeSize => "Take control of size",
        }
    }
}
pub(crate) fn tab_label_padding(tab: Rect, scale: f32) -> f32 {
    (TAB_LABEL_PADDING * scale).min(tab.width * 0.14)
}

/// Bounds shared by painting and pointer input for the focused terminal's role tabs.
pub fn session_tabs(pane: &PaneRect, scale: f32) -> [(PaneRole, Rect); 3] {
    let strip = pane.tab_strip(scale);
    let left = strip.x + 4.0 * scale;
    let right = strip.right();
    let width = ((right - left) / 3.0).clamp(0.0, 84.0 * scale);
    [PaneRole::Agent, PaneRole::Service, PaneRole::Runner].map(|role| {
        let index = match role {
            PaneRole::Agent => 0.,
            PaneRole::Service => 1.,
            PaneRole::Runner => 2.,
        };
        (
            role,
            Rect::new(left + width * index, strip.y, width, strip.height),
        )
    })
}

/// Inputs required to solve the workspace layout for a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutInput {
    pub window_w: f32,
    pub window_h: f32,
    pub scale_factor: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub sidebar_override: Option<bool>,
    pub has_top_banner: bool,
    pub zoomed: bool,
    pub focused_role: PaneRole,
    pub runner_has_failure: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Session(PaneId),
    PreviousPage(PaneId),
    NextPage(PaneId),
}

impl TabKind {
    pub fn target(self) -> PaneId {
        match self {
            Self::Session(id) | Self::PreviousPage(id) | Self::NextPage(id) => id,
        }
    }

    pub fn session(self) -> Option<PaneId> {
        match self {
            Self::Session(id) => Some(id),
            Self::PreviousPage(_) | Self::NextPage(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamedTab {
    pub kind: TabKind,
    pub label: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageTabLayout {
    pub rect: Rect,
    pub close: Rect,
}

/// Computed rectangles for the sidebar, optional top banner, and visible semantic panes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WorkspaceLayout {
    pub workspace_header: Option<Rect>,
    pub agent_board: Option<crate::agent_board::BoardLayout>,
    pub insight_rows: Vec<(PaneRole, Rect)>,
    pub compact_recap: Option<Rect>,
    pub close_tab: Option<(PaneId, Rect)>,
    pub named_tabs: Vec<NamedTab>,
    pub preview_tab: Option<ImageTabLayout>,
    pub terminal_tools: Vec<(TerminalTool, Rect)>,
    pub stacked: bool,
    pub run_tests_button: Option<Rect>,
    pub launch_button: Option<Rect>,
    pub layout_button: Option<Rect>,
    pub cargo_bar: Option<Rect>,
    pub cargo_presets: [bool; 2],
    pub widget_bar: Option<Rect>,
    pub widget_buttons: Vec<(Option<usize>, Rect)>,
    pub widget_rows: Vec<footer::WidgetFooterRow>,
    pub widget_details: Vec<(usize, Rect)>,
    pub failed_run_buttons: Vec<(WorkspaceId, Rect)>,
    pub sidebar_sharing: Option<(WorkspaceId, Rect)>,
    pub sidebar_first: usize,
    pub sidebar_content: Option<std::sync::Arc<crate::sidebar_content::SidebarContent>>,
    pub sidebar_toggle: Option<Rect>,
    pub sidebar: Option<Rect>,
    pub banner: Option<Rect>,
    pub persistence_notice: Option<Rect>,
    pub panes: Vec<PaneRect>,
}

pub fn persistence_notice_rect(available: Rect, scale: f32, warning: &str) -> Rect {
    let text_width = (available.width / scale - 2. * PERSISTENCE_NOTICE_HORIZONTAL_INSET).max(1.);
    // Reserve enough lines for chrome fonts whose average advance varies by platform.
    let columns = (text_width / 8.5).max(1.) as usize;
    let mut lines = 1;
    let mut used = 0;
    for word in warning.split_whitespace() {
        let length = word.chars().count();
        if used > 0 && used + 1 + length > columns {
            lines += 1;
            used = 0;
        }
        if length > columns {
            lines += (length - 1) / columns;
            used = (length - 1) % columns + 1;
        } else {
            used += length + usize::from(used > 0);
        }
    }
    let height = (lines as f32 * PERSISTENCE_NOTICE_LINE_HEIGHT
        + 2. * PERSISTENCE_NOTICE_VERTICAL_INSET
        + 1.)
        * scale;
    Rect::new(
        available.x,
        available.y,
        available.width,
        height.min(available.height),
    )
}

impl WorkspaceLayout {
    pub fn set_terminal_tools(
        &mut self,
        role: PaneRole,
        tools: &[TerminalTool],
        badge_width: f32,
        scale: f32,
    ) {
        let Some(pane) = self.panes.iter_mut().find(|pane| pane.role == role) else {
            return;
        };
        let row = pane.tab_strip(scale);
        let width = 24. * scale;
        let pitch = 26. * scale;
        let edge = row.right() - 4. * scale;
        let room = edge - row.x;
        let capacity = ((room - 64. * scale) / pitch).max(0.) as usize;
        let capacity = if badge_width > 0. {
            capacity.min(((room - 88. * scale - badge_width) / pitch).max(1.) as usize)
        } else {
            capacity
        };
        let tools: &[TerminalTool] = if capacity >= tools.len() {
            tools
        } else if capacity >= 2 {
            &[TerminalTool::Find, TerminalTool::Actions]
        } else if capacity == 1 {
            &[TerminalTool::Actions]
        } else {
            return;
        };
        if tools.is_empty() || row.height < 18. * scale {
            return;
        }
        let height = (26. * scale).min(row.height);
        let left = edge - tools.len() as f32 * pitch;
        let top = row.y + (row.height - height) / 2.;
        pane.terminal_tools_bounds = Some(Rect::new(left, top, edge - left, height));
        self.terminal_tools = tools
            .iter()
            .enumerate()
            .map(|(index, tool)| {
                (
                    *tool,
                    Rect::new(left + index as f32 * pitch, top, width, height),
                )
            })
            .collect();
    }

    pub fn preview_panel(&self, state: &crate::state::AppState) -> Option<Rect> {
        if !state.image_preview_selected() {
            return None;
        }
        self.pane(state.focused_role).map(|pane| {
            let view = pane.viewport;
            let bottom = pane
                .terminal_footer
                .map_or(view.bottom(), |footer| footer.bottom());
            Rect {
                height: bottom - view.y,
                ..view
            }
        })
    }

    pub fn place_preview_tab(&mut self, role: PaneRole, badge: Option<Rect>, scale: f32) {
        let Some(pane) = self.pane(role) else { return };
        let strip = pane.tab_strip(scale);
        let right = badge.map_or(strip.right(), |badge| {
            strip.right().min(badge.x - 4. * scale)
        });
        let room = right - strip.x;
        let width = (room * 0.45)
            .clamp(40. * scale, 168. * scale)
            .min(room - 29. * scale);
        if width < 30. * scale {
            return;
        }
        let rect = Rect::new(right - width, strip.y, width, strip.height);
        let close_width = (24. * scale).min((width * 0.42).max(15. * scale));
        let close = Rect::new(rect.right() - close_width, rect.y, close_width, rect.height);
        self.preview_tab = Some(ImageTabLayout { rect, close });
    }

    pub fn reserve_insights(&mut self, roles: &[PaneRole], scale: f32, cell_h: f32) {
        let [pane] = self.panes.as_mut_slice() else {
            return;
        };
        if roles.is_empty() || pane.role != PaneRole::Agent {
            return;
        }
        let height = (28. * scale).min(pane.viewport.height * 0.1);
        if height < 18. * scale {
            return;
        }
        let stacked = pane.outer.width < 580. * scale;
        let total = if stacked {
            height * roles.len() as f32
        } else {
            height
        };
        pane.outer.height -= total;
        pane.viewport.height -= total;
        pane.rows = (pane.viewport.height / cell_h.max(1.)).floor().max(1.) as u16;
        let width = if stacked {
            pane.outer.width
        } else {
            pane.outer.width / roles.len() as f32
        };
        for (i, &role) in roles.iter().enumerate() {
            let (dx, dy) = if stacked {
                (0., i as f32 * height)
            } else {
                (i as f32 * width, 0.)
            };
            self.insight_rows.push((
                role,
                Rect::new(pane.outer.x + dx, pane.outer.bottom() + dy, width, height),
            ));
        }
    }

    pub fn cargo_buttons(
        &self,
        scale: f32,
    ) -> impl Iterator<Item = (crate::assignments::CargoPreset, Rect)> {
        let presets = self.cargo_presets;
        let count = presets.into_iter().filter(|shown| *shown).count() as f32;
        self.cargo_bar
            .filter(|_| count > 0.)
            .into_iter()
            .flat_map(move |bar| {
                let gap = 8. * scale;
                let button_budget = (bar.width - (count + 1.) * gap).max(0.);
                // Leave space for one readable widget or the overflow button before
                // widening the Cargo actions to their normal desktop size.
                let widget_room = if self.widget_bar.is_some() {
                    let slot =
                        (WIDGET_BUTTON_MIN_LOGICAL_WIDTH + 2. * WIDGET_BUTTON_GAP_LOGICAL) * scale;
                    (button_budget - count * 72. * scale).clamp(0., slot)
                } else {
                    0.
                };
                let width = ((button_budget - widget_room) / count).min(112. * scale);
                crate::assignments::CargoPreset::ALL
                    .into_iter()
                    .zip(presets)
                    .filter_map(|(preset, shown)| shown.then_some(preset))
                    .enumerate()
                    .map(move |(index, preset)| {
                        (
                            preset,
                            Rect::new(
                                bar.x + gap + index as f32 * (width + gap),
                                bar.y + 4. * scale,
                                width,
                                (bar.height - 8. * scale).max(0.),
                            ),
                        )
                    })
            })
    }

    pub fn enable_launch_button(&mut self, scale: f32) {
        let Some(header) = self.sidebar_toggle else {
            return;
        };
        let right = self.rail_action_edge(header, scale);
        let width = (72. * scale).min((right - header.x) * 0.7);
        self.launch_button = Some(Rect::new(right - width, header.y, width, header.height));
    }

    pub fn workspace_disclosure(&self, scale: f32) -> Option<Rect> {
        let mut header = self.sidebar_toggle?;
        let arrows = self.sidebar_content.as_ref().and_then(|list| list.arrows);
        let right = arrows.map_or(header.right(), |(up, _)| up.x);
        let settings = self
            .workspace_toolbar(scale)
            .is_none()
            .then(|| settings_button(header, arrows, scale));
        let right = [
            self.layout_button,
            self.launch_button,
            self.run_tests_button,
            settings,
        ]
        .into_iter()
        .flatten()
        .map(|rect| rect.x)
        .fold(right, f32::min);
        header.width = (right - header.x).max(0.);
        Some(header)
    }

    fn rail_action_edge(&self, header: Rect, scale: f32) -> f32 {
        let arrows = self.sidebar_content.as_ref().and_then(|list| list.arrows);
        if self.workspace_toolbar(scale).is_some() {
            arrows.map_or(header.right(), |(up, _)| up.x)
        } else {
            settings_button(header, arrows, scale).x
        }
    }

    pub fn enable_layout_button(&mut self, scale: f32) {
        let Some(header) = self.sidebar_toggle else {
            return;
        };
        let settings = settings_button(
            header,
            self.sidebar_content.as_ref().and_then(|list| list.arrows),
            scale,
        );
        let right = self
            .run_tests_button
            .or(self.launch_button)
            .unwrap_or(settings)
            .x;
        let width = 52. * scale;
        if right - header.x >= width + 32. * scale {
            self.layout_button = Some(Rect::new(right - width, header.y, width, header.height));
        }
    }

    pub fn enable_run_tests(&mut self, scale: f32) {
        let Some(header) = self.sidebar_toggle else {
            return;
        };
        let width = if self.workspace_toolbar(scale).is_some() {
            64.
        } else {
            68.
        } * scale;
        let right = self
            .launch_button
            .map_or_else(|| self.rail_action_edge(header, scale), |launch| launch.x);
        let reserve = if self.launch_button.is_some() {
            84.
        } else {
            42.
        };
        if right - header.x >= width + reserve * scale {
            self.run_tests_button = Some(Rect::new(right - width, header.y, width, header.height));
        }
    }

    pub fn set_named_tabs(
        &mut self,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        scale: f32,
    ) {
        let [pane] = self.panes.as_slice() else {
            return;
        };
        self.place_named_tabs(pane.tab_strip(scale), entries, focused, false, scale);
    }

    pub fn set_split_named_tabs(
        &mut self,
        role: PaneRole,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        badge: Option<Rect>,
        scale: f32,
    ) {
        let Some(index) = self.panes.iter().position(|pane| pane.role == role) else {
            return;
        };
        let mut strip = self.panes[index].tab_strip(scale);
        if let Some(badge) = badge {
            strip.width = strip.width.min((badge.x - strip.x - 4. * scale).max(0.));
        }
        self.place_named_tabs(strip, entries, focused, true, scale);
        self.panes[index].has_split_tabs = !self.named_tabs.is_empty();
    }

    fn place_named_tabs(
        &mut self,
        strip: Rect,
        entries: &[(PaneId, String)],
        focused: Option<PaneId>,
        split: bool,
        scale: f32,
    ) {
        let left = strip.x + 3. * scale;
        let right = self
            .preview_tab
            .map_or(strip.right(), |tab| tab.rect.x - 3. * scale);
        let available = (right - left).max(0.);
        if entries.is_empty() || available < 1. {
            return;
        }
        let NamedTabPage {
            start,
            end,
            width,
            arrow_width,
            compact,
            mut spare,
            selected_extra,
        } = named_tab_page(entries, focused, available, split, scale);
        let mut x = left;
        let mut push = |kind, label: String, w| {
            self.named_tabs.push(NamedTab {
                kind,
                label,
                rect: Rect::new(x, strip.y, w, strip.height),
            });
            x += w;
        };
        if let Some(arrow_width) = arrow_width {
            push(
                TabKind::PreviousPage(entries[(start + entries.len() - 1) % entries.len()].0),
                if compact { "‹" } else { "‹ Prev" }.into(),
                arrow_width,
            );
        }
        for (id, label) in &entries[start..end] {
            let extra = if arrow_width.is_some() {
                0.
            } else if Some(*id) == focused {
                selected_extra
            } else {
                let extra = preferred_tab_extra(label, 0., width, scale).min(spare);
                spare -= extra;
                extra
            };
            push(TabKind::Session(*id), label.clone(), width + extra);
        }
        if let Some(arrow_width) = arrow_width {
            push(
                TabKind::NextPage(entries[end % entries.len()].0),
                if compact { "›" } else { "Next ›" }.into(),
                arrow_width,
            );
        }
        if let Some(tab) = &mut self.preview_tab {
            let left = (x + 3. * scale).min(tab.rect.x);
            tab.close.x -= tab.rect.x - left;
            tab.rect.x = left;
        }
        if !split
            && let Some(id) = focused
            && let Some(tab) = self
                .named_tabs
                .iter()
                .rev()
                .find(|tab| tab.kind == TabKind::Session(id))
            && tab.rect.width >= 52. * scale
        {
            let rect = tab.rect;
            let width = (TAB_CLOSE_LOGICAL_WIDTH * scale).min(rect.width - 30. * scale);
            self.close_tab = Some((
                id,
                Rect::new(rect.right() - width, rect.y, width, rect.height),
            ));
        }
    }

    pub fn terminal_search_pane(&self, state: &crate::state::AppState) -> Option<&PaneRect> {
        let pane_id = state.search.as_ref()?.pane_id;
        self.panes
            .iter()
            .find(|pane| state.pane_id_for_role(pane.role) == Some(pane_id))
    }

    pub fn terminal_search_bar(&self, state: &crate::state::AppState, scale: f32) -> Option<Rect> {
        self.terminal_search_pane(state)
            .map(|pane| overlays::search_bar_rect(pane, scale))
    }

    pub fn workspace_toolbar(&self, scale: f32) -> Option<WorkspaceToolbar> {
        let header = self.workspace_header?;
        let narrow = header.width < 220. * scale;
        let edge = if narrow { 4. } else { 10. } * scale;
        let gap = if narrow { 2. } else { 4. } * scale;
        let height = 30. * scale;
        let available = (header.width - 2. * edge - 5. * gap) / scale;
        let board_labeled = available >= 120. + 4. * 22. + 36.;
        let minimum_utility = if narrow { 18. } else { 22. };
        let board_width = if board_labeled {
            120.
        } else if narrow {
            18.
        } else {
            26.
        } * scale;
        let remaining = available - board_width / scale;
        if remaining < 4. * minimum_utility {
            return None;
        }
        let utility_width = ((remaining - 88.) / 4.).clamp(minimum_utility, 32.) * scale;
        let mut x = header.right() - edge - 4. * utility_width - board_width - 5. * gap;
        let controls = WorkspaceControl::ALL.map(|control| {
            let width = if control == WorkspaceControl::AgentBoard {
                board_width
            } else {
                utility_width
            };
            let rect = Rect::new(x, header.y + (header.height - height) / 2., width, height);
            x += width
                + if control == WorkspaceControl::AgentBoard {
                    2. * gap
                } else {
                    gap
                };
            (control, rect)
        });
        let title = Rect::new(
            header.x + edge,
            header.y,
            (controls[0].1.x - header.x - 2. * edge).max(0.),
            header.height,
        );
        Some(WorkspaceToolbar {
            title,
            controls,
            board_labeled,
        })
    }

    pub fn command_palette_button(&self, scale: f32) -> Option<Rect> {
        self.workspace_toolbar(scale)
            .map(|toolbar| toolbar.rect(WorkspaceControl::SearchCommands))
    }

    pub fn pane(&self, role: PaneRole) -> Option<&PaneRect> {
        self.panes.iter().find(|p| p.role == role)
    }
}

struct NamedTabPage {
    start: usize,
    end: usize,
    width: f32,
    arrow_width: Option<f32>,
    compact: bool,
    spare: f32,
    selected_extra: f32,
}

fn named_tab_page(
    entries: &[(PaneId, String)],
    focused: Option<PaneId>,
    available: f32,
    split: bool,
    scale: f32,
) -> NamedTabPage {
    let minimum = if split { 76. } else { 100. };
    let preferred = if split { 96. } else { 148. };
    let capacity = ((available / (minimum * scale)).floor() as usize)
        .max(3)
        .min(entries.len());
    let index = entries
        .iter()
        .position(|(id, _)| Some(*id) == focused)
        .unwrap_or(0);
    let overflow = entries.len() > capacity || (entries.len() >= 3 && available < 150. * scale);
    let visible = if overflow { capacity - 2 } else { capacity };
    let start = (index / visible * visible).min(entries.len() - visible);
    let compact = overflow && available < 300. * scale;
    let compact_arrow_width = (available / 4.).min(26. * scale);
    let width = if compact {
        (available - 2. * compact_arrow_width) / visible as f32
    } else {
        (available / capacity as f32).min(preferred * scale)
    };
    // Keep the selected tab readable first, then fit longer labels into any spare width.
    let spare = (available - width * capacity as f32).max(0.);
    let selected_extra = if !overflow && focused == Some(entries[index].0) {
        let close = if split { 0. } else { TAB_CLOSE_LOGICAL_WIDTH };
        preferred_tab_extra(&entries[index].1, close, width, scale).min(spare)
    } else {
        0.
    };
    NamedTabPage {
        start,
        end: start + visible,
        width,
        arrow_width: overflow.then_some(if compact { compact_arrow_width } else { width }),
        compact,
        spare: spare - selected_extra,
        selected_extra,
    }
}

fn preferred_tab_extra(label: &str, close_width: f32, width: f32, scale: f32) -> f32 {
    let text_width = unicode_width::UnicodeWidthStr::width(label) as f32 * 9.;
    let preferred = (text_width + 2. * TAB_LABEL_PADDING + 36. + close_width).min(240.);
    (preferred * scale - width).max(0.)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceControl {
    SearchCommands,
    TerminalLayout,
    AgentBoard,
    Theme,
    Settings,
}

impl WorkspaceControl {
    pub const ALL: [Self; 5] = [
        Self::SearchCommands,
        Self::TerminalLayout,
        Self::AgentBoard,
        Self::Theme,
        Self::Settings,
    ];

    pub fn label(self, state: &crate::state::AppState) -> &'static str {
        match self {
            Self::SearchCommands => "Search commands",
            Self::TerminalLayout if state.zoomed => "Split terminals",
            Self::TerminalLayout => "Focus terminal",
            Self::AgentBoard => "Agent Board",
            Self::Theme => state.settings.diagnostics.theme.standard_toggle_label(),
            Self::Settings => "Workspace settings",
        }
    }

    pub fn hit_target(self) -> HitTarget {
        match self {
            Self::SearchCommands => HitTarget::OpenCommands,
            Self::TerminalLayout => HitTarget::ToggleLayout,
            Self::AgentBoard => HitTarget::OpenAgentBoard,
            Self::Theme => HitTarget::ToggleTheme,
            Self::Settings => HitTarget::WorkspaceSettings,
        }
    }
}

pub struct WorkspaceToolbar {
    pub title: Rect,
    pub board_labeled: bool,
    pub controls: [(WorkspaceControl, Rect); 5],
}

impl WorkspaceToolbar {
    pub fn rect(&self, control: WorkspaceControl) -> Rect {
        self.controls
            .iter()
            .find(|(kind, _)| *kind == control)
            .unwrap()
            .1
    }
}

/// Result of hit-testing a physical pixel coordinate against a `WorkspaceLayout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    ToggleSidebar,
    ToggleLayout,
    RunCargo(crate::assignments::CargoPreset),
    WorkspaceSettings,
    SidebarPageUp,
    SidebarPageDown,
    SidebarPanel(crate::sidebar_content::SidebarPanel),
    SidebarWorkspace(usize),
    SidebarWorkspaceClose(usize),
    SidebarFailedRun(WorkspaceId),
    SidebarNewWorkspace,
    SidebarNewWorktree,
    SidebarSharing(WorkspaceId),
    RunTests,
    OpenWorkspaceActions,
    OpenCommands,
    OpenAgentBoard,
    ToggleTheme,
    Widget(PaneRole),
    CustomWidget(Option<usize>),
    WidgetDetails(usize),
    WidgetElementAction { widget: usize, element: usize },
    SessionTab(PaneRole),
    SelectSession(PaneId),
    CloseSession(PaneId),
    SelectImageTab,
    CloseImageTab,
    PaneHeaderAction(PaneRole),
    TerminalTool(TerminalTool),
    PaneViewport { role: PaneRole, col: u16, row: u16 },
    PaneHeader(PaneRole),
    None,
}

/// Computes terminal `(cols, rows)` fitting inside `viewport`, clamped to at least `(1, 1)`.
pub fn cell_grid_size(viewport: Rect, cell_w: f32, cell_h: f32) -> (u16, u16) {
    let cols = if cell_w.is_finite() && cell_w > 0.0 && viewport.width > 0.0 {
        (viewport.width / cell_w)
            .floor()
            .clamp(1.0, u16::MAX as f32) as u16
    } else {
        1
    };
    let rows = if cell_h.is_finite() && cell_h > 0.0 && viewport.height > 0.0 {
        (viewport.height / cell_h)
            .floor()
            .clamp(1.0, u16::MAX as f32) as u16
    } else {
        1
    };
    (cols, rows)
}

fn build_pane_rect(
    role: PaneRole,
    outer: Rect,
    metrics: &LayoutMetrics,
    cell_w: f32,
    cell_h: f32,
    runner_has_failure: bool,
    zoomed: bool,
) -> PaneRect {
    let pill_logical_w = match role {
        PaneRole::Agent => Some(AGENT_PILL_LOGICAL_WIDTH),
        PaneRole::Runner if runner_has_failure => Some(RUNNER_PILL_LOGICAL_WIDTH),
        PaneRole::Service | PaneRole::Runner => None,
    };

    let header_row_height = if zoomed {
        FOCUSED_HEADER_LOGICAL_HEIGHT * metrics.scale_factor
    } else if outer.height >= 200.0 * metrics.scale_factor {
        36.0 * metrics.scale_factor
    } else {
        metrics.header_height
    };
    let narrow = outer.width < 420. * metrics.scale_factor;
    let wrap_action = narrow
        && pill_logical_w.is_some()
        && outer.width < (if zoomed { 200. } else { 280. }) * metrics.scale_factor
        && outer.height
            >= (header_row_height * 3.)
                .max(header_row_height * 2. + 2. * metrics.viewport_pad + cell_h);
    let header_rows = if wrap_action { 2. } else { 1. };
    let header_h = (header_row_height * header_rows).min(outer.height.max(0.0));
    let header = Rect::new(outer.x, outer.y, outer.width.max(0.0), header_h);
    let action_pill = pill_logical_w.and_then(|logical_w| {
        let margin_x = PILL_MARGIN_X_LOGICAL * metrics.scale_factor;
        let margin_y = PILL_MARGIN_Y_LOGICAL * metrics.scale_factor
            + (header_row_height - metrics.header_height) * 0.5;
        let max_w = (header.width - 2.0 * margin_x).max(0.0);
        let logical_w = if narrow { 72. } else { logical_w };
        let pill_w = (logical_w * metrics.scale_factor).min(max_w);
        let pill_h = (header.height.min(header_row_height) - 2.0 * margin_y).max(0.0);
        if pill_w > 0.0 && pill_h > 0.0 {
            Some(Rect::new(
                header.right() - margin_x - pill_w,
                header.bottom() - margin_y - pill_h,
                pill_w,
                pill_h,
            ))
        } else {
            None
        }
    });

    let body_y = outer.y + header_h;
    let body_h = (outer.height - header_h).max(0.0);
    let pad_x = metrics.viewport_pad.min(outer.width.max(0.0) * 0.5);
    let pad_y = metrics.viewport_pad.min(body_h * 0.5);
    let viewport = Rect::new(
        outer.x + pad_x,
        body_y + pad_y,
        (outer.width - 2.0 * pad_x).max(0.0),
        (body_h - 2.0 * pad_y).max(0.0),
    );

    let (cols, rows) = cell_grid_size(viewport, cell_w, cell_h);

    PaneRect {
        role,
        outer,
        header,
        viewport,
        terminal_footer: None,
        has_split_tabs: false,
        action_pill,
        terminal_tools_bounds: None,
        cols,
        rows,
    }
}

/// Pure geometry solver for Daedalus's fixed 3-pane semantic workspace layout.
pub fn compute_layout(input: &LayoutInput) -> WorkspaceLayout {
    compute_split_layout(input, &PaneSplits::default())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divider {
    Column,
    RightRow,
    UpperRow,
    LowerRow,
}

impl Divider {
    pub fn is_column(self) -> bool {
        self == Self::Column
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerChange {
    Decrease,
    Increase,
    Minimum,
    Maximum,
    Percent(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerGeometry {
    pub divider: Divider,
    pub bounds: Rect,
    pub origin: f32,
    pub extent: f32,
    pub center: f32,
}

impl DividerGeometry {
    pub fn grip(self, scale: f32) -> Rect {
        let bounds = self.bounds;
        let length = 24. * scale;
        let thickness = 2. * scale;
        if self.divider.is_column() {
            let length = length.min(bounds.height);
            Rect::new(
                self.center - thickness / 2.,
                bounds.y + (bounds.height - length) / 2.,
                thickness,
                length,
            )
        } else {
            let length = length.min(bounds.width);
            Rect::new(
                bounds.x + (bounds.width - length) / 2.,
                self.center - thickness / 2.,
                length,
                thickness,
            )
        }
    }
}

impl WorkspaceLayout {
    /// Shared divider hit regions and visible grips, based on the final pane geometry.
    pub fn dividers(&self, scale: f32) -> Vec<DividerGeometry> {
        let [agent, service, runner] = self.panes.as_slice() else {
            return Vec::new();
        };
        let (agent, service, runner) = (agent.outer, service.outer, runner.outer);
        let reach = 5. * scale;
        let row = |divider, center: f32, from: Rect, origin, end| DividerGeometry {
            divider,
            bounds: Rect::new(from.x, center - reach, from.width, 2. * reach),
            origin,
            extent: end - origin,
            center,
        };
        if self.stacked {
            vec![
                row(
                    Divider::UpperRow,
                    service.y,
                    service,
                    agent.y,
                    runner.bottom(),
                ),
                row(
                    Divider::LowerRow,
                    runner.y,
                    runner,
                    agent.y,
                    runner.bottom(),
                ),
            ]
        } else {
            let gutter = (service.x - agent.right()) / 2.;
            let origin = agent.x - gutter;
            let center = agent.right() + gutter;
            vec![
                DividerGeometry {
                    divider: Divider::Column,
                    bounds: Rect::new(center - reach, agent.y, 2. * reach, agent.height),
                    origin,
                    extent: service.right() + gutter - origin,
                    center,
                },
                row(
                    Divider::RightRow,
                    service.bottom() + gutter,
                    service,
                    service.y - gutter,
                    runner.bottom() + gutter,
                ),
            ]
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PaneSplits {
    column: f32,
    right_row: f32,
    upper: f32,
    lower: f32,
}

impl Default for PaneSplits {
    fn default() -> Self {
        Self {
            column: AGENT_WIDTH_RATIO,
            right_row: 0.5,
            upper: 0.5,
            lower: 0.75,
        }
    }
}

impl PaneSplits {
    pub fn portable(&self, split_view: bool) -> daedalus_proto::workbench::WorkbenchLayout {
        daedalus_proto::workbench::WorkbenchLayout {
            split_view,
            splits: [
                ("column", self.column),
                ("right_row", self.right_row),
                ("upper", self.upper),
                ("lower", self.lower),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), (value * 1000.).round() as u16))
            .collect(),
        }
    }

    pub fn from_portable(layout: &daedalus_proto::workbench::WorkbenchLayout) -> Self {
        let mut splits = Self::default();
        let get = |name| {
            layout
                .splits
                .get(name)
                .map(|value| f32::from(*value) / 1000.)
        };
        if let Some(value) = get("column") {
            splits.move_divider(Divider::Column, value);
        }
        if let Some(value) = get("right_row") {
            splits.move_divider(Divider::RightRow, value);
        }
        if let Some(value) = get("lower") {
            splits.lower = value.clamp(0.2, 0.9);
        }
        splits.move_divider(Divider::UpperRow, get("upper").unwrap_or(splits.upper));
        splits
    }
    pub fn fraction(self, divider: Divider) -> f32 {
        match divider {
            Divider::Column => self.column,
            Divider::RightRow => self.right_row,
            Divider::UpperRow => self.upper,
            Divider::LowerRow => self.lower,
        }
    }

    pub fn limits(self, divider: Divider) -> (f32, f32) {
        match divider {
            Divider::Column | Divider::RightRow => (0.15, 0.85),
            Divider::UpperRow => (0.1, self.lower - 0.1),
            Divider::LowerRow => (self.upper + 0.1, 0.9),
        }
    }

    pub fn adjust_divider(&mut self, divider: Divider, change: DividerChange) {
        let fraction = self.fraction(divider);
        let (min, max) = self.limits(divider);
        let value = match change {
            DividerChange::Decrease => fraction - 0.025,
            DividerChange::Increase => fraction + 0.025,
            DividerChange::Minimum => min,
            DividerChange::Maximum => max,
            DividerChange::Percent(percent) => f32::from(percent) / 100.,
        };
        self.move_divider(divider, value);
    }

    pub fn move_divider(&mut self, divider: Divider, fraction: f32) {
        let (min, max) = self.limits(divider);
        let fraction = fraction.clamp(min, max);
        match divider {
            Divider::Column => self.column = fraction,
            Divider::RightRow => self.right_row = fraction,
            Divider::UpperRow => self.upper = fraction,
            Divider::LowerRow => self.lower = fraction,
        }
    }
}

struct WorkbenchCanvas {
    bounds: Rect,
    stacked: bool,
    sidebar: Option<Rect>,
    sidebar_toggle: Option<Rect>,
    banner: Option<Rect>,
    compact_recap: Option<Rect>,
}

fn resolve_workbench_canvas(input: &LayoutInput, metrics: &LayoutMetrics) -> WorkbenchCanvas {
    let window_w = input.window_w.max(0.0);
    let window_h = input.window_h.max(0.0);

    let min_split_width = MIN_SPLIT_CANVAS_LOGICAL_WIDTH * metrics.scale_factor;
    let show_sidebar = input.sidebar_override.unwrap_or(
        window_w >= metrics.sidebar_width + min_split_width
            && (!input.zoomed
                || (window_w >= 900.0 * metrics.scale_factor
                    && window_h >= 520.0 * metrics.scale_factor)),
    );
    let (sidebar, sidebar_w) = if show_sidebar {
        let mut w = metrics.sidebar_width.min(window_w);
        if input.zoomed && input.sidebar_override.is_none() {
            let terminal_h = (window_h
                - FOCUSED_HEADER_LOGICAL_HEIGHT * metrics.scale_factor
                - 2.0 * metrics.viewport_pad)
                .max(1.0);
            let required_width = (window_w * window_h * (2.0 / 3.0) / terminal_h).ceil();
            w = w.min((window_w - required_width - 2.0 * metrics.viewport_pad).max(0.0));
        }
        (Some(Rect::new(0.0, 0.0, w, window_h)), w)
    } else {
        (None, 0.0)
    };

    let canvas_x = sidebar_w;
    let canvas_w = (window_w - sidebar_w).max(0.0);

    let sidebar_toggle = (window_w > 0.0 && window_h > 0.0).then(|| {
        Rect::new(
            sidebar.map_or(0., |rect| rect.x),
            0.0,
            sidebar.map_or(window_w, |rect| rect.width),
            metrics.sidebar_header_height.min(window_h),
        )
    });
    let canvas_top = if sidebar.is_none() {
        sidebar_toggle.map_or(0.0, |rect| rect.bottom())
    } else {
        0.0
    };

    let canvas_y = canvas_top;
    let mut canvas_h = (window_h - canvas_y).max(0.0);
    let compact_recap =
        if input.zoomed && sidebar.is_none() && input.sidebar_override != Some(false) {
            let terminal_width = (canvas_w - 2. * metrics.viewport_pad).max(1.);
            let required_height = window_w * window_h * (2. / 3.) / terminal_width
                + FOCUSED_HEADER_LOGICAL_HEIGHT * metrics.scale_factor
                + 2. * metrics.viewport_pad;
            let height = (canvas_h - required_height).min(window_h * 0.19).max(0.);
            canvas_h -= height;
            Some(Rect::new(canvas_x, canvas_y + canvas_h, canvas_w, height))
        } else {
            None
        };
    let banner = input.has_top_banner.then(|| {
        let margin = 8. * metrics.scale_factor;
        let width = (canvas_w - 2. * margin).clamp(0., 520. * metrics.scale_factor);
        let height = metrics.banner_height.min((canvas_h - margin).max(0.));
        Rect::new(
            canvas_x + (canvas_w - width - margin).max(0.),
            canvas_y + (canvas_h - height - margin).max(0.),
            width,
            height,
        )
    });

    WorkbenchCanvas {
        bounds: Rect::new(canvas_x, canvas_y, canvas_w, canvas_h),
        stacked: canvas_w < min_split_width,
        sidebar,
        sidebar_toggle,
        banner,
        compact_recap,
    }
}

fn split_pane_bounds(
    canvas: &WorkbenchCanvas,
    metrics: &LayoutMetrics,
    splits: &PaneSplits,
    cell_h: f32,
) -> [Rect; 3] {
    let Rect {
        x: canvas_x,
        y: canvas_y,
        width: canvas_w,
        height: canvas_h,
    } = canvas.bounds;
    if canvas.stacked {
        // Reserve a readable terminal row for each role when the window is short.
        let one_row = metrics.header_height + 2. * metrics.viewport_pad + cell_h.max(0.);
        let minimum = one_row.min(canvas_h / 3.);
        let lower = (canvas_h * splits.lower)
            .max(2. * minimum)
            .min(canvas_h - minimum);
        let agent_h = (canvas_h * splits.upper).max(minimum).min(lower - minimum);
        let service_h = lower - agent_h;
        [
            Rect::new(canvas_x, canvas_y, canvas_w, agent_h),
            Rect::new(canvas_x, canvas_y + agent_h, canvas_w, service_h),
            Rect::new(
                canvas_x,
                canvas_y + agent_h + service_h,
                canvas_w,
                canvas_h - agent_h - service_h,
            ),
        ]
    } else {
        let agent_w = canvas_w * splits.column;
        let right_w = (canvas_w - agent_w).max(0.0);
        let top_h = canvas_h * splits.right_row;
        let bot_h = (canvas_h - top_h).max(0.0);

        let gutter = (4.0 * metrics.scale_factor).min(canvas_h * 0.02);
        let inset =
            |x, y, w, h| Rect::new(x + gutter, y + gutter, w - 2.0 * gutter, h - 2.0 * gutter);
        let agent_outer = inset(canvas_x, canvas_y, agent_w, canvas_h);
        let service_outer = inset(canvas_x + agent_w, canvas_y, right_w, top_h);
        let runner_outer = inset(canvas_x + agent_w, canvas_y + top_h, right_w, bot_h);

        [agent_outer, service_outer, runner_outer]
    }
}

pub fn compute_split_layout(input: &LayoutInput, splits: &PaneSplits) -> WorkspaceLayout {
    let metrics = LayoutMetrics::for_scale(input.scale_factor);
    let canvas = resolve_workbench_canvas(input, &metrics);
    let build = |role, outer| {
        build_pane_rect(
            role,
            outer,
            &metrics,
            input.cell_w,
            input.cell_h,
            input.runner_has_failure,
            input.zoomed,
        )
    };
    let panes = if input.zoomed {
        vec![build(input.focused_role, canvas.bounds)]
    } else {
        [PaneRole::Agent, PaneRole::Service, PaneRole::Runner]
            .into_iter()
            .zip(split_pane_bounds(&canvas, &metrics, splits, input.cell_h))
            .map(|(role, outer)| build(role, outer))
            .collect()
    };

    WorkspaceLayout {
        workspace_header: None,
        agent_board: None,
        insight_rows: Vec::new(),
        widget_bar: None,
        widget_buttons: Vec::new(),
        widget_rows: Vec::new(),
        widget_details: Vec::new(),
        compact_recap: canvas.compact_recap,
        close_tab: None,
        named_tabs: Vec::new(),
        preview_tab: None,
        terminal_tools: Vec::new(),
        sidebar_toggle: canvas.sidebar_toggle,
        run_tests_button: None,
        launch_button: None,
        layout_button: None,
        cargo_bar: None,
        cargo_presets: [true; 2],
        failed_run_buttons: Vec::new(),
        sidebar_sharing: None,
        sidebar_first: 0,
        sidebar_content: None,
        stacked: canvas.stacked,
        sidebar: canvas.sidebar,
        banner: canvas.banner,
        persistence_notice: None,
        panes,
    }
}

/// Geometry shared by sidebar painting, scrolling and hit testing.
pub struct SidebarList {
    pub visible: std::ops::Range<usize>,
    pub arrows: Option<(Rect, Rect)>,
}

impl SidebarList {
    pub fn new(sidebar: Rect, count: usize, first: usize, scale: f32) -> Self {
        let m = LayoutMetrics::for_scale(scale);
        let available = (sidebar.height
            - m.sidebar_header_height
            - m.sidebar_pad
            - m.sidebar_new_btn_height
            - m.sidebar_row_gap)
            .max(0.0);
        let mut capacity =
            (available / (m.sidebar_row_height + m.sidebar_row_gap)).floor() as usize;
        if capacity == 0 && available >= m.header_height {
            capacity = 1;
        }
        let capacity = capacity.min(count);
        let start = first.min(count.saturating_sub(capacity));
        let arrows = (capacity > 0 && count > capacity).then(|| {
            let width = (24. * m.scale_factor).min(sidebar.width * 0.25);
            let right = sidebar.right() - m.sidebar_pad;
            (
                Rect::new(
                    right - 2.0 * width,
                    sidebar.y,
                    width,
                    m.sidebar_header_height,
                ),
                Rect::new(right - width, sidebar.y, width, m.sidebar_header_height),
            )
        });
        Self {
            visible: start..start + capacity,
            arrows,
        }
    }

    pub fn reveal(&self, index: usize) -> usize {
        if index < self.visible.start {
            index
        } else if index >= self.visible.end {
            (index + 1).saturating_sub(self.visible.len())
        } else {
            self.visible.start
        }
    }
}

/// Computes the rectangle of workspace row `index` inside the sidebar.
pub fn sidebar_workspace_rect(sidebar: Rect, index: usize, scale_factor: f32) -> Rect {
    let m = LayoutMetrics::for_scale(scale_factor);
    let x = sidebar.x + m.sidebar_pad;
    let w = (sidebar.width - 2.0 * m.sidebar_pad).max(0.0);
    let y = sidebar.y
        + m.sidebar_header_height
        + (index as f32) * (m.sidebar_row_height + m.sidebar_row_gap);
    let footer_top =
        sidebar.bottom() - m.sidebar_pad - m.sidebar_new_btn_height - m.sidebar_row_gap;
    Rect::new(x, y, w, m.sidebar_row_height.min((footer_top - y).max(0.0)))
}

/// Keeps the failed-run action inside the card and clear of its close control.
pub fn sidebar_failed_run_rect(card: Rect, scale_factor: f32) -> Rect {
    let s = LayoutMetrics::for_scale(scale_factor).scale_factor;
    let right = (card.right() - 32.0 * s).max(card.x);
    let left = (right - 54.0 * s).max(card.x);
    let top = (card.y + 3.0 * s).min(card.bottom());
    Rect::new(left, top, right - left, (card.bottom() - top).min(22.0 * s))
}

/// Computes the compact `×` close button rectangle in the top-right corner of a sidebar workspace card.
pub fn sidebar_workspace_close_rect(card: Rect, scale_factor: f32) -> Rect {
    let s = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let w = (24. * s).min(card.width.max(0.));
    let y = (card.y + 4. * s).min(card.bottom());
    let h = (20. * s).min((card.bottom() - y).max(0.));
    let x = (card.right() - w - 4. * s).max(card.x);
    Rect::new(x, y, w, h)
}

fn sidebar_footer_buttons_y(sidebar: Rect, workspace_count: usize, m: &LayoutMetrics) -> f32 {
    let after_cards = sidebar.y
        + m.sidebar_header_height
        + (workspace_count as f32) * (m.sidebar_row_height + m.sidebar_row_gap);
    after_cards
        .min(sidebar.bottom() - m.sidebar_pad - m.sidebar_new_btn_height)
        .max(sidebar.y + m.sidebar_header_height.min(sidebar.height))
}

fn sidebar_creation_rects(sidebar: Rect, count: usize, scale: f32) -> [Rect; 2] {
    let m = LayoutMetrics::for_scale(scale);
    let s = m.scale_factor;
    let inset = (8. * s).min(sidebar.width * 0.05);
    let gap = (6. * s).min(sidebar.width * 0.05);
    let width = ((sidebar.width - 2. * inset - gap) / 2.).clamp(0., 98. * s);
    let y = sidebar_footer_buttons_y(sidebar, count, &m);
    let height = m.sidebar_new_btn_height.min((sidebar.bottom() - y).max(0.));
    let x = sidebar.x + inset;
    [
        Rect::new(x, y, width, height),
        Rect::new(x + width + gap, y, width, height),
    ]
}

/// Computes the rectangle of the workspace creation action inside the sidebar.
pub fn sidebar_new_workspace_rect(sidebar: Rect, count: usize, scale: f32) -> Rect {
    sidebar_creation_rects(sidebar, count, scale)[0]
}

/// Computes the rectangle of the worktree creation action next to Workspace.
pub fn sidebar_new_worktree_rect(sidebar: Rect, count: usize, scale: f32) -> Rect {
    sidebar_creation_rects(sidebar, count, scale)[1]
}

/// Settings occupies the end of the workspace heading, before any paging arrows.
pub fn settings_button(header: Rect, arrows: Option<(Rect, Rect)>, scale: f32) -> Rect {
    let right = arrows.map_or(header.right(), |(up, _)| up.x);
    let width = (64. * scale).min((right - header.x) * 0.48);
    Rect::new(right - width, header.y, width, header.height)
}

/// Hit-tests a physical pixel coordinate `(x, y)` against the current `WorkspaceLayout`.
pub fn hit_test(
    layout: &WorkspaceLayout,
    workspace_count: usize,
    scale_factor: f32,
    cell_w: f32,
    cell_h: f32,
    x: f32,
    y: f32,
) -> HitTarget {
    let point = (x, y);
    if let Some(tab) = layout.preview_tab {
        if tab.close.contains(x, y) {
            return HitTarget::CloseImageTab;
        }
        if tab.rect.contains(x, y) {
            return HitTarget::SelectImageTab;
        }
    }
    if let Some(target) = footer_target(layout, scale_factor, point) {
        return target;
    }
    if let Some(toolbar) = layout.workspace_toolbar(scale_factor)
        && let Some((control, _)) = toolbar
            .controls
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
    {
        return control.hit_target();
    }
    let fallback = layout
        .sidebar
        .filter(|_| layout.sidebar_content.is_none())
        .map(|rect| {
            SidebarContent::plain(workspace_count, rect, layout.sidebar_first, scale_factor)
        });
    let list = layout.sidebar_content.as_deref().or(fallback.as_ref());
    if let Some(target) = workbench_controls_target(layout, list, scale_factor, point) {
        return target;
    }
    if layout.sidebar.is_some_and(|sidebar| sidebar.contains(x, y)) {
        return sidebar_target(
            layout,
            list.expect("visible sidebar has content"),
            scale_factor,
            point,
        );
    }

    layout
        .panes
        .iter()
        .find_map(|pane| {
            pane_target(
                layout,
                pane,
                workspace_count > 0,
                scale_factor,
                (cell_w, cell_h),
                point,
            )
        })
        .unwrap_or(HitTarget::None)
}

fn footer_target(
    layout: &WorkspaceLayout,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    for row in &layout.widget_rows {
        if let Some(element) = row.cells.iter().position(|cell| {
            matches!(cell.kind, footer::WidgetFooterCellKind::Button) && cell.bounds.contains(x, y)
        }) {
            return Some(HitTarget::WidgetElementAction {
                widget: row.widget,
                element,
            });
        }
    }
    if let Some((widget, _)) = layout
        .widget_details
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::WidgetDetails(*widget));
    }
    if let Some((index, _)) = layout
        .widget_buttons
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::CustomWidget(*index));
    }
    if let Some((preset, _)) = layout
        .cargo_buttons(scale_factor)
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::RunCargo(preset));
    }
    if let Some((role, _)) = layout.insight_rows.iter().find(|(_, r)| r.contains(x, y)) {
        return Some(HitTarget::Widget(*role));
    }
    None
}

fn workbench_controls_target(
    layout: &WorkspaceLayout,
    list: Option<&SidebarContent>,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    if let Some((up, down)) = list.and_then(|list| list.arrows) {
        if up.contains(x, y) {
            return Some(HitTarget::SidebarPageUp);
        }
        if down.contains(x, y) {
            return Some(HitTarget::SidebarPageDown);
        }
    }
    if layout
        .layout_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::ToggleLayout);
    }
    if layout
        .launch_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::OpenWorkspaceActions);
    }
    if layout
        .run_tests_button
        .is_some_and(|button| button.contains(x, y))
    {
        return Some(HitTarget::RunTests);
    }
    if layout.workspace_toolbar(scale_factor).is_none()
        && layout.sidebar_toggle.is_some_and(|rect| {
            settings_button(rect, list.and_then(|l| l.arrows), scale_factor).contains(x, y)
        })
    {
        return Some(HitTarget::WorkspaceSettings);
    }
    if layout
        .sidebar_toggle
        .is_some_and(|rect| rect.contains(x, y))
    {
        return Some(HitTarget::ToggleSidebar);
    }
    None
}

fn sidebar_target(
    layout: &WorkspaceLayout,
    list: &SidebarContent,
    scale_factor: f32,
    (x, y): (f32, f32),
) -> HitTarget {
    if let Some(&(workspace, _)) = layout
        .failed_run_buttons
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return HitTarget::SidebarFailedRun(workspace);
    }
    for (row, rect) in list.rows[list.visible.clone()].iter().zip(&list.rects) {
        if !list.viewport.contains(x, y) {
            break;
        }
        if let SidebarRow::Disclosure(panel, _) = row
            && rect.contains(x, y)
        {
            return HitTarget::SidebarPanel(*panel);
        }
        if let SidebarRow::Workspace(i) = row
            && rect.contains(x, y)
        {
            if sidebar_workspace_close_rect(*rect, scale_factor).contains(x, y) {
                return HitTarget::SidebarWorkspaceClose(*i);
            }
            return HitTarget::SidebarWorkspace(*i);
        }
    }
    if list.new_workspace.contains(x, y) {
        return HitTarget::SidebarNewWorkspace;
    }
    if list.new_worktree.contains(x, y) {
        return HitTarget::SidebarNewWorktree;
    }
    if let Some((workspace, rect)) = layout.sidebar_sharing
        && rect.contains(x, y)
    {
        return HitTarget::SidebarSharing(workspace);
    }
    HitTarget::None
}

fn pane_target(
    layout: &WorkspaceLayout,
    pane: &PaneRect,
    has_workspace: bool,
    scale_factor: f32,
    (cell_w, cell_h): (f32, f32),
    (x, y): (f32, f32),
) -> Option<HitTarget> {
    if !has_workspace && pane.header.contains(x, y) {
        return Some(HitTarget::None);
    }
    if let Some(pill) = pane.action_pill
        && pill.contains(x, y)
    {
        return Some(HitTarget::PaneHeaderAction(pane.role));
    }
    if let Some((tool, _)) = layout
        .terminal_tools
        .iter()
        .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::TerminalTool(*tool));
    }
    if let Some((id, rect)) = layout.close_tab
        && rect.contains(x, y)
    {
        return Some(HitTarget::CloseSession(id));
    }
    if let Some(tab) = layout.named_tabs.iter().find(|tab| tab.rect.contains(x, y)) {
        return Some(HitTarget::SelectSession(tab.kind.target()));
    }
    if layout.named_tabs.is_empty()
        && layout.panes.len() == 1
        && let Some((role, _)) = session_tabs(pane, scale_factor)
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
    {
        return Some(HitTarget::SessionTab(role));
    }
    if pane.header.contains(x, y) {
        return Some(HitTarget::PaneHeader(pane.role));
    }
    pane.viewport
        .contains(x, y)
        .then(|| HitTarget::PaneViewport {
            role: pane.role,
            col: viewport_cell(x - pane.viewport.x, cell_w, pane.cols),
            row: viewport_cell(y - pane.viewport.y, cell_h, pane.rows),
        })
}

fn viewport_cell(offset: f32, size: f32, count: u16) -> u16 {
    if size > 0.0 {
        ((offset / size).floor().max(0.0) as u16).min(count.saturating_sub(1))
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_input() -> LayoutInput {
        LayoutInput {
            window_w: 1240.0,
            window_h: 800.0,
            scale_factor: 1.0,
            cell_w: 8.0,
            cell_h: 16.0,
            sidebar_override: None,
            has_top_banner: false,
            zoomed: false,
            focused_role: PaneRole::Agent,
            runner_has_failure: false,
        }
    }

    #[test]
    fn workspace_toolbar_controls_fit_narrow_and_wide_workspaces_and_share_hit_targets() {
        for (width, scale) in [
            (120., 1.),
            (180., 1.),
            (260., 1.),
            (320., 1.),
            (480., 1.5),
            (1440., 1.),
        ] {
            let header = Rect::new(0., 0., width, 40. * scale);
            let layout = WorkspaceLayout {
                workspace_header: Some(header),
                ..WorkspaceLayout::default()
            };
            let toolbar = layout.workspace_toolbar(scale).unwrap();
            assert_eq!(toolbar.board_labeled, width / scale >= 284.);
            let mut last_edge = toolbar.title.right();
            for (control, rect) in toolbar.controls {
                assert!(rect.x >= last_edge && rect.right() <= header.right());
                assert!(rect.y >= header.y && rect.bottom() <= header.bottom());
                assert_eq!(
                    hit_test(&layout, 1, scale, 8., 16., rect.x + 1., rect.y + 1.),
                    control.hit_target()
                );
                last_edge = rect.right();
            }
        }
    }

    #[test]
    fn unzoomed_layout_splits_55_22_5_22_5_percent() {
        let layout = compute_layout(&default_input());
        let sidebar = layout.sidebar.expect("sidebar should be visible");
        assert_eq!(sidebar, Rect::new(0.0, 0.0, 240.0, 800.0));
        assert!(layout.banner.is_none());
        assert_eq!(layout.panes.len(), 3);

        let agent = layout.pane(PaneRole::Agent).unwrap();
        let service = layout.pane(PaneRole::Service).unwrap();
        let runner = layout.pane(PaneRole::Runner).unwrap();
        assert_eq!(agent.outer, Rect::new(244.0, 4.0, 542.0, 792.0));
        assert_eq!(service.outer, Rect::new(794.0, 4.0, 442.0, 392.0));
        assert_eq!(runner.outer, Rect::new(794.0, 404.0, 442.0, 392.0));

        // Agent always gets preset action pill; Service never; Runner only on failure
        assert_eq!(agent.action_pill.unwrap().width, 116.0);
        assert!(service.action_pill.is_none());
        assert!(runner.action_pill.is_none());
    }

    #[test]
    fn resizing_updates_terminal_rectangles_in_both_layouts() {
        let mut input = default_input();
        let mut splits = PaneSplits::default();
        splits.move_divider(Divider::Column, 0.7);
        splits.move_divider(Divider::RightRow, 0.625);
        let wide = compute_split_layout(&input, &splits);
        assert_eq!(wide.pane(PaneRole::Agent).unwrap().outer.width, 692.);
        assert_eq!(wide.pane(PaneRole::Runner).unwrap().outer.y, 504.);

        input.window_w = 320.;
        splits.move_divider(Divider::UpperRow, 0.35);
        splits.move_divider(Divider::LowerRow, 0.8);
        let narrow = compute_split_layout(&input, &splits);
        let agent = narrow.pane(PaneRole::Agent).unwrap().outer;
        let runner = narrow.pane(PaneRole::Runner).unwrap().outer;
        let height = runner.bottom() - agent.y;
        assert!((agent.height - height * 0.35).abs() < 0.01);
        assert!((runner.height - height * 0.2).abs() < 0.01);
    }

    #[test]
    fn focused_tabs_have_room_for_labels_and_the_close_button() {
        for scale in [1., 1.5, 2.] {
            let entries = [
                (PaneId::new(), "Claude".into()),
                (PaneId::new(), "Codex".into()),
                (PaneId::new(), "Exited 0 · Cargo Test".into()),
            ];
            let mut layout = compute_layout(&LayoutInput {
                window_w: 1000. * scale,
                window_h: 600. * scale,
                scale_factor: scale,
                zoomed: true,
                ..default_input()
            });
            layout.set_named_tabs(&entries, Some(entries[1].0), scale);
            let active = layout.named_tabs[1].rect;
            let (_, close) = layout.close_tab.unwrap();
            assert_eq!(active.height, 34. * scale);
            assert_eq!(close.width, 28. * scale);
            assert!(layout.named_tabs[2].rect.width >= 180. * scale);
            assert_eq!(close.right(), active.right());
            assert!(layout.named_tabs[2].rect.right() <= layout.panes[0].tab_strip(scale).right());
        }
    }

    #[test]
    fn wide_header_uses_spare_space_for_the_selected_terminal_title() {
        let entries = [
            (PaneId::new(), "Agent".into()),
            (PaneId::new(), "Service".into()),
            (PaneId::new(), "Exited 3 · Runner".into()),
        ];
        let mut layout = compute_layout(&LayoutInput {
            window_w: 1440.,
            zoomed: true,
            ..default_input()
        });
        layout.set_named_tabs(&entries, Some(entries[2].0), 1.);
        let tab = layout.named_tabs[2].rect;
        assert!(tab.width >= 160.);
        assert!(tab.right() <= layout.panes[0].tab_strip(1.).right());
        assert_eq!(layout.close_tab.unwrap().1.right(), tab.right());
    }

    #[test]
    fn cargo_bar_buttons_map_to_their_own_presets() {
        let mut layout = compute_layout(&default_input());
        layout.cargo_bar = Some(Rect::new(0., 800., 480., CARGO_BAR_LOGICAL_HEIGHT));
        let buttons = layout.cargo_buttons(1.).collect::<Vec<_>>();
        assert_eq!(buttons.len(), 2);
        assert!(buttons[0].1.right() < buttons[1].1.x);
        for (preset, rect) in buttons {
            assert_eq!(
                hit_test(&layout, 1, 1., 8., 16., rect.x + 4., rect.y + 4.),
                HitTarget::RunCargo(preset)
            );
        }
    }

    #[test]
    fn layout_switch_has_a_separate_header_target_in_both_views() {
        for (zoomed, scale) in [(true, 1.), (false, 1.5)] {
            let mut layout = compute_layout(&LayoutInput {
                window_w: 1200. * scale,
                window_h: 700. * scale,
                scale_factor: scale,
                zoomed,
                ..default_input()
            });
            layout.enable_run_tests(scale);
            layout.enable_layout_button(scale);
            let view = layout.layout_button.unwrap();
            let run = layout.run_tests_button.unwrap();
            assert!(view.right() <= run.x);
            assert_eq!(
                hit_test(&layout, 1, scale, 8., 16., view.x + 1., view.y + 1.),
                HitTarget::ToggleLayout
            );
            assert_eq!(layout.panes.len(), if zoomed { 1 } else { 3 });
        }
    }

    #[test]
    fn saved_test_button_has_its_own_workspace_header_target() {
        for scale in [1., 1.5, 2.] {
            let mut layout = compute_layout(&LayoutInput {
                scale_factor: scale,
                ..default_input()
            });
            layout.enable_run_tests(scale);
            let button = layout.run_tests_button.unwrap();
            assert!(
                button.right() <= settings_button(layout.sidebar_toggle.unwrap(), None, scale).x
            );
            assert_eq!(
                hit_test(
                    &layout,
                    1,
                    scale,
                    8.,
                    16.,
                    button.x + 8. * scale,
                    button.y + 5. * scale
                ),
                HitTarget::RunTests
            );
        }
    }

    #[test]
    fn overflowing_session_tabs_reveal_and_select_the_requested_pane() {
        let entries: Vec<_> = (0..12)
            .map(|i| (PaneId::new(), format!("Session {i}")))
            .collect();
        let mut layout = compute_layout(&LayoutInput {
            window_w: 320.,
            window_h: 480.,
            zoomed: true,
            ..default_input()
        });
        layout.set_named_tabs(&entries, Some(entries[6].0), 1.);
        assert!(
            layout
                .named_tabs
                .iter()
                .any(|tab| tab.kind == TabKind::Session(entries[6].0) && tab.label == "Session 6")
        );
        for tab in &layout.named_tabs {
            let rect = tab.rect;
            assert_eq!(
                hit_test(
                    &layout,
                    1,
                    1.,
                    8.,
                    16.,
                    rect.x + rect.width * 0.5,
                    rect.y + rect.height * 0.5
                ),
                HitTarget::SelectSession(tab.kind.target())
            );
        }
        if let Some((id, button)) = layout.close_tab {
            assert_eq!(id, entries[6].0);
            assert_eq!(
                hit_test(&layout, 1, 1., 8., 16., button.x + 1., button.y + 1.),
                HitTarget::CloseSession(id)
            );
        }
        let previous = layout.named_tabs.first().unwrap();
        assert_eq!(previous.kind, TabKind::PreviousPage(entries[5].0));
        let next = layout.named_tabs.last().unwrap();
        assert_eq!(next.label, "›"); // Compact paging reserves width for the selected terminal.
        assert_eq!(next.kind, TabKind::NextPage(entries[7].0));
    }

    #[test]
    fn empty_workbench_header_does_not_offer_terminal_actions() {
        let input = LayoutInput {
            zoomed: true,
            ..default_input()
        };
        let layout = compute_layout(&input);
        let pane = &layout.panes[0];
        let pill = pane.action_pill.unwrap();
        assert_eq!(
            hit_test(
                &layout,
                0,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                pill.x + 1.,
                pill.y + 1.
            ),
            HitTarget::None
        );
    }

    #[test]
    fn compact_headers_keep_terminal_paging_separate_from_preset_and_failure_actions() {
        for scale in [1., 2.] {
            for role in [PaneRole::Agent, PaneRole::Runner] {
                let entries: Vec<_> = (0..5)
                    .map(|n| (PaneId::new(), format!("Session {n}")))
                    .collect();
                let mut layout = compute_layout(&LayoutInput {
                    window_w: 320. * scale,
                    window_h: 568. * scale,
                    scale_factor: scale,
                    sidebar_override: Some(true),
                    zoomed: true,
                    focused_role: role,
                    runner_has_failure: true,
                    ..default_input()
                });
                layout.set_named_tabs(&entries, Some(entries[2].0), scale);
                let pill = layout.panes[0].action_pill.unwrap();
                let hit = |r: Rect| {
                    hit_test(
                        &layout,
                        1,
                        scale,
                        8.,
                        16.,
                        r.x + r.width / 2.,
                        r.y + r.height / 2.,
                    )
                };
                assert_eq!(hit(pill), HitTarget::PaneHeaderAction(role));
                assert_eq!(layout.named_tabs.len(), 3);
                for (i, tab) in layout.named_tabs.iter().enumerate() {
                    assert_eq!(tab.kind.target(), entries[i + 1].0);
                    assert!(tab.rect.bottom() <= pill.y);
                    assert_eq!(hit(tab.rect), HitTarget::SelectSession(tab.kind.target()));
                }
                assert!(layout.named_tabs[1].rect.width >= 36. * scale);
                assert!(layout.panes[0].viewport.y >= pill.bottom());
            }
        }
    }

    #[test]
    fn focused_terminal_uses_two_thirds_of_default_viewport() {
        for (w, h) in [
            (320., 480.),
            (640., 320.),
            (900., 520.),
            (1280., 800.),
            (2560., 1080.),
        ] {
            for s in [1., 2.] {
                let layout = compute_layout(&LayoutInput {
                    window_w: w * s,
                    window_h: h * s,
                    scale_factor: s,
                    zoomed: true,
                    has_top_banner: true,
                    ..default_input()
                });
                assert!(
                    layout.panes[0].viewport.area() >= w * h * s * s * 2. / 3.,
                    "{w}x{h} at {s}"
                );
            }
        }
    }

    #[test]
    fn zoomed_layout_gives_focused_role_100_percent_of_canvas() {
        let mut input = default_input();
        input.zoomed = true;
        input.focused_role = PaneRole::Runner;
        input.runner_has_failure = true;

        let layout = compute_layout(&input);
        assert_eq!(layout.panes.len(), 1);
        let pane = &layout.panes[0];
        assert_eq!(pane.role, PaneRole::Runner);
        assert_eq!(pane.outer, Rect::new(240.0, 0.0, 1000.0, 800.0));
        assert!(pane.action_pill.is_some());
    }

    #[test]
    fn workspace_rail_stays_on_the_left_in_focus_and_split() {
        for scale in [1., 2.] {
            for zoomed in [false, true] {
                let layout = compute_layout(&LayoutInput {
                    window_w: 1280. * scale,
                    window_h: 800. * scale,
                    scale_factor: scale,
                    zoomed,
                    ..default_input()
                });
                let rail = layout.sidebar.unwrap();
                assert_eq!(rail, Rect::new(0., 0., 240. * scale, 800. * scale));
                assert!(layout.panes.iter().all(|pane| pane.outer.x >= rail.right()));
                let header = layout.sidebar_toggle.unwrap();
                assert_eq!(header.x, rail.x);
                assert_eq!(header.width, rail.width);
                assert_eq!(
                    hit_test(&layout, 1, scale, 8., 16., 12. * scale, 16. * scale),
                    HitTarget::ToggleSidebar
                );
            }
        }
    }

    #[test]
    fn feedback_does_not_change_terminal_geometry() {
        for (width, height) in [(320., 480.), (960., 640.), (1440., 900.)] {
            for zoomed in [false, true] {
                let mut input = LayoutInput {
                    window_w: width,
                    window_h: height,
                    zoomed,
                    ..default_input()
                };
                let idle = compute_layout(&input);
                input.has_top_banner = true;
                let feedback = compute_layout(&input);
                assert!(feedback.banner.is_some());
                assert_eq!(
                    idle.panes, feedback.panes,
                    "{width}×{height}, zoomed={zoomed}"
                );
                assert_eq!(idle.sidebar, feedback.sidebar);
            }
        }
    }

    #[test]
    fn collapsed_navigation_and_feedback_stay_inside_the_workbench() {
        let mut input = default_input();
        input.sidebar_override = Some(false);
        input.has_top_banner = true;
        input.scale_factor = 2.0;
        input.window_w = 2480.0;

        let layout = compute_layout(&input);
        assert!(layout.sidebar.is_none());
        let banner = layout.banner.expect("banner should exist");
        let toggle = layout.sidebar_toggle.unwrap();
        assert_eq!(toggle, Rect::new(0.0, 0.0, 2480.0, 64.0));
        assert_eq!(banner.right(), input.window_w - 16.);
        assert_eq!(banner.bottom(), input.window_h - 16.);

        let agent = layout.pane(PaneRole::Agent).unwrap();
        assert_eq!(agent.outer.x, 8.0);
        assert_eq!(agent.outer.y, toggle.bottom() + 8.0);
        assert_eq!(agent.outer.bottom(), input.window_h - 8.0);
    }

    #[test]
    fn opening_workspaces_in_a_narrow_focused_terminal_exposes_full_controls() {
        for scale in [1., 2.] {
            let input = LayoutInput {
                window_w: 320. * scale,
                window_h: 568. * scale,
                zoomed: true,
                scale_factor: scale,
                sidebar_override: Some(true),
                ..default_input()
            };
            let layout = compute_layout(&input);
            let sidebar = layout.sidebar.unwrap();
            assert_eq!(sidebar.width, SIDEBAR_LOGICAL_WIDTH * scale);
            assert_eq!(layout.panes[0].outer.x, sidebar.right());
            let list = crate::sidebar_content::SidebarContent::plain(10, sidebar, 0, scale);
            let settings = settings_button(layout.sidebar_toggle.unwrap(), list.arrows, scale);
            assert_eq!(settings.width, 64. * scale);
            for (rect, target) in [
                (settings, HitTarget::WorkspaceSettings),
                (list.new_workspace, HitTarget::SidebarNewWorkspace),
                (list.new_worktree, HitTarget::SidebarNewWorktree),
            ] {
                assert_eq!(
                    hit_test(
                        &layout,
                        10,
                        scale,
                        input.cell_w,
                        input.cell_h,
                        rect.x + rect.width / 2.,
                        rect.y + rect.height / 2.
                    ),
                    target
                );
            }
        }
    }

    #[test]
    fn sidebar_disclosure_remains_clickable_after_resize_and_reopen() {
        for scale in [1.0, 2.0] {
            let mut input = default_input();
            input.scale_factor = scale;
            for (width, visible) in [(320.0, false), (1920.0, false), (1920.0, true)] {
                input.window_w = width * scale;
                input.sidebar_override = Some(visible);
                let layout = compute_layout(&input);
                let header = layout.sidebar_toggle.expect("visible workspace disclosure");
                assert_eq!(layout.sidebar.is_some(), visible);
                assert_eq!(
                    hit_test(
                        &layout,
                        1,
                        scale,
                        input.cell_w,
                        input.cell_h,
                        header.x + 12.0 * scale,
                        header.y + header.height / 2.0
                    ),
                    HitTarget::ToggleSidebar
                );
                let agent = layout.pane(PaneRole::Agent).unwrap();
                let gutter = if width == 320.0 { 0.0 } else { 4.0 * scale };
                if visible {
                    assert_eq!(agent.outer.y, gutter);
                    assert_eq!(agent.outer.x, header.right() + gutter);
                } else {
                    assert_eq!(agent.outer.y, header.bottom() + gutter);
                    assert_eq!(agent.outer.x, gutter);
                }
            }
        }
    }

    #[test]
    fn short_stacked_workbench_keeps_a_full_terminal_row_in_each_pane() {
        for scale in [1., 1.5, 2.] {
            let input = LayoutInput {
                window_w: 420. * scale,
                window_h: 230. * scale,
                cell_h: 16. * scale,
                scale_factor: scale,
                has_top_banner: true,
                ..default_input()
            };
            let layout = compute_layout(&input);
            assert!(layout.stacked);
            assert_eq!(layout.panes.len(), 3);
            for pane in &layout.panes {
                assert!(pane.viewport.height >= input.cell_h, "{:?}", pane.role);
            }
            assert_eq!(layout.panes.last().unwrap().outer.bottom(), input.window_h);
        }
    }

    #[test]
    fn narrow_windows_stack_all_roles_and_keep_them_reachable_at_both_scales() {
        for scale in [1.0, 2.0] {
            let mut input = default_input();
            input.scale_factor = scale;
            input.window_w = 320.0 * scale;
            input.window_h = 568.0 * scale;
            input.cell_w *= scale;
            input.cell_h *= scale;
            input.has_top_banner = true;
            let layout = compute_layout(&input);
            assert!(layout.sidebar.is_none());
            assert!(layout.stacked);
            assert_eq!(
                hit_test(
                    &layout,
                    0,
                    scale,
                    input.cell_w,
                    input.cell_h,
                    8.0 * scale,
                    8.0 * scale
                ),
                HitTarget::ToggleSidebar
            );
            let mut top = layout.sidebar_toggle.unwrap().bottom();
            for pane in &layout.panes {
                assert_eq!(pane.outer.y, top);
                assert_eq!(pane.outer.width, input.window_w);
                assert_eq!(pane.cols, 38);
                assert!(pane.rows > 0);
                assert!(
                    matches!(hit_test(&layout, 0, scale, input.cell_w, input.cell_h, pane.viewport.x, pane.viewport.y), HitTarget::PaneViewport {role, ..} if role == pane.role)
                );
                top = pane.outer.bottom();
            }
            assert_eq!(top, input.window_h);
            input.sidebar_override = Some(true);
            assert!(compute_layout(&input).sidebar.is_some());
            input.zoomed = true;
            input.focused_role = PaneRole::Runner;
            assert_eq!(compute_layout(&input).panes.len(), 1);
        }
    }

    #[test]
    fn failed_run_button_is_independent_of_card_and_close_at_each_scale() {
        for scale in [1.0, 1.5, 2.0] {
            let input = LayoutInput {
                window_w: 640.0 * scale,
                window_h: 420.0 * scale,
                scale_factor: scale,
                sidebar_override: Some(true),
                ..default_input()
            };
            let mut layout = compute_layout(&input);
            let row = sidebar_workspace_rect(layout.sidebar.unwrap(), 0, scale);
            let button = sidebar_failed_run_rect(row, scale);
            let close = sidebar_workspace_close_rect(row, scale);
            let hit = |layout: &WorkspaceLayout, rect: Rect| {
                hit_test(
                    layout,
                    1,
                    scale,
                    input.cell_w,
                    input.cell_h,
                    rect.x + rect.width / 2.0,
                    rect.y + rect.height / 2.0,
                )
            };
            assert_eq!(hit(&layout, button), HitTarget::SidebarWorkspace(0));
            let workspace = WorkspaceId::new();
            layout.failed_run_buttons.push((workspace, button));
            assert_eq!(hit(&layout, button), HitTarget::SidebarFailedRun(workspace));
            assert_eq!(hit(&layout, close), HitTarget::SidebarWorkspaceClose(0));
            assert_eq!(hit(&layout, row), HitTarget::SidebarWorkspace(0));
        }
    }

    #[test]
    fn sidebar_page_reveals_active_workspace_and_keeps_footer_reachable() {
        for scale in [1.0, 2.0] {
            let mut input = default_input();
            input.sidebar_override = Some(true);
            input.scale_factor = scale;
            input.window_w = 640.0 * scale;
            input.window_h = 420.0 * scale;
            let mut layout = compute_layout(&input);
            let sidebar = layout.sidebar.unwrap();
            let count = 50;
            let first = SidebarList::new(sidebar, count, 0, scale);
            assert_eq!(first.visible, 0..5);
            layout.sidebar_first = first.reveal(49);
            let list = SidebarList::new(sidebar, count, layout.sidebar_first, scale);
            assert_eq!(list.visible, 45..50);
            assert_eq!(list.reveal(48), 45);
            assert_eq!(list.reveal(1), 1);

            let hit = |rect: Rect| {
                hit_test(
                    &layout,
                    count,
                    scale,
                    8.0 * scale,
                    16.0 * scale,
                    rect.x + rect.width / 2.0,
                    rect.y + rect.height / 2.0,
                )
            };
            let scene = SidebarContent::plain(count, sidebar, layout.sidebar_first, scale);
            let bottom_card = *scene.rects.last().unwrap();
            assert_eq!(hit(bottom_card), HitTarget::SidebarWorkspace(49));
            assert_eq!(
                hit(sidebar_workspace_close_rect(bottom_card, scale)),
                HitTarget::SidebarWorkspaceClose(49)
            );
            let workspace_btn = sidebar_new_workspace_rect(sidebar, count, scale);
            let worktree_btn = sidebar_new_worktree_rect(sidebar, count, scale);
            assert!(bottom_card.bottom() <= workspace_btn.y);
            assert!(worktree_btn.bottom() <= sidebar.bottom());
            assert_eq!(hit(workspace_btn), HitTarget::SidebarNewWorkspace);
            assert_eq!(hit(worktree_btn), HitTarget::SidebarNewWorktree);
            let (up, down) = list.arrows.unwrap();
            assert_eq!(hit(up), HitTarget::SidebarPageUp);
            assert_eq!(hit(down), HitTarget::SidebarPageDown);
            assert_eq!(SidebarList::new(sidebar, 2, 47, scale).visible, 0..2);
        }
    }

    #[test]
    fn short_sidebar_keeps_one_condensed_workspace_card_above_footer() {
        let sidebar = Rect::new(0.0, 0.0, 240.0, 120.0);
        let list = SidebarList::new(sidebar, 10, 9, 1.0);
        assert_eq!(list.visible, 9..10);
        let card = sidebar_workspace_rect(sidebar, 0, 1.0);
        assert!(card.height >= HEADER_LOGICAL_HEIGHT && card.height < SIDEBAR_ROW_LOGICAL_HEIGHT);
        assert!(card.bottom() <= sidebar_new_workspace_rect(sidebar, 10, 1.0).y);
    }

    #[test]
    fn cell_grid_size_clamps_to_at_least_one_by_one() {
        assert_eq!(
            cell_grid_size(Rect::new(0.0, 0.0, 0.0, 0.0), 8.0, 16.0),
            (1, 1)
        );
        assert_eq!(
            cell_grid_size(Rect::new(0.0, 0.0, 3.0, 5.0), 8.0, 16.0),
            (1, 1)
        );
        assert_eq!(
            cell_grid_size(Rect::new(0.0, 0.0, 80.0, 160.0), 0.0, -4.0),
            (1, 1)
        );
        assert_eq!(
            cell_grid_size(Rect::new(0.0, 0.0, 85.0, 170.0), 8.0, 16.0),
            (10, 10)
        );

        let mut tiny = default_input();
        tiny.window_w = 10.0;
        tiny.window_h = 10.0;
        let layout = compute_layout(&tiny);
        for pane in &layout.panes {
            assert!(pane.cols >= 1);
            assert!(pane.rows >= 1);
        }
    }

    #[test]
    fn hit_test_identifies_cells_headers_action_pills_and_sidebar() {
        let mut input = default_input();
        input.runner_has_failure = true;
        let layout = compute_layout(&input);

        let agent = layout.pane(PaneRole::Agent).unwrap();
        let runner = layout.pane(PaneRole::Runner).unwrap();

        // Hit Agent viewport cell (col=3, row=2)
        let cell_x = agent.viewport.x + 3.0 * input.cell_w + 1.0;
        let cell_y = agent.viewport.y + 2.0 * input.cell_h + 1.0;
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                cell_x,
                cell_y
            ),
            HitTarget::PaneViewport {
                role: PaneRole::Agent,
                col: 3,
                row: 2,
            }
        );

        // Hit Agent header (left side, away from action pill)
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                agent.header.x + 10.0,
                agent.header.y + 10.0,
            ),
            HitTarget::PaneHeader(PaneRole::Agent)
        );

        // Hit Agent action pill
        let agent_pill = agent.action_pill.unwrap();
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                agent_pill.x + 4.0,
                agent_pill.y + 4.0,
            ),
            HitTarget::PaneHeaderAction(PaneRole::Agent)
        );

        // Hit Runner failure action pill
        let runner_pill = runner.action_pill.unwrap();
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                runner_pill.x + 4.0,
                runner_pill.y + 4.0,
            ),
            HitTarget::PaneHeaderAction(PaneRole::Runner)
        );

        // Hit sidebar workspace 1, its close button, and "+ New Workspace" button
        let sidebar = layout.sidebar.unwrap();
        let ws1 = sidebar_workspace_rect(sidebar, 1, input.scale_factor);
        let close1 = sidebar_workspace_close_rect(ws1, input.scale_factor);
        assert!(close1.x >= ws1.x && close1.right() <= ws1.right());
        assert!(close1.y >= ws1.y && close1.bottom() <= ws1.bottom());
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                close1.x + 2.0,
                close1.y + 2.0,
            ),
            HitTarget::SidebarWorkspaceClose(1)
        );
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                ws1.x + 10.0,
                ws1.y + 10.0,
            ),
            HitTarget::SidebarWorkspace(1)
        );

        let new_btn = sidebar_new_workspace_rect(sidebar, 2, input.scale_factor);
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                new_btn.x + 10.0,
                new_btn.y + 10.0,
            ),
            HitTarget::SidebarNewWorkspace
        );

        let new_wt_btn = sidebar_new_worktree_rect(sidebar, 2, input.scale_factor);
        assert_eq!(new_wt_btn.y, new_btn.y);
        assert!(new_wt_btn.x >= new_btn.right());
        assert!(new_wt_btn.right() <= sidebar.right());
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                new_wt_btn.x + 10.0,
                new_wt_btn.y + 10.0,
            ),
            HitTarget::SidebarNewWorktree
        );

        // Outside window returns None
        assert_eq!(
            hit_test(
                &layout,
                2,
                input.scale_factor,
                input.cell_w,
                input.cell_h,
                -5.0,
                -5.0
            ),
            HitTarget::None
        );
    }
}
