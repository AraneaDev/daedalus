use crate::layout::{
    LayoutMetrics, Rect, SCROLLBAR_GUTTER, SIDEBAR_NEW_BTN_LOGICAL_HEIGHT,
    SIDEBAR_ROW_LOGICAL_HEIGHT, SidebarList, sidebar_new_workspace_rect, sidebar_new_worktree_rect,
    vertical_scrollbar,
};
use crate::state::{AppState, WorkspaceView};
use daedalus_proto::{
    AgentState, ContainerHealth, ExternalStatus, GitWorkspaceStatus, PaneRole, PaneStatus,
    StatusLevel,
};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum SidebarRow {
    Workspace(usize),
    Repository(String),
    Heading(String),
    Detail(String, Option<StatusLevel>),
    RailActions,
    Recap(crate::recap::RecapEntry),
    Disclosure(SidebarPanel, bool),
    PanelLine(SidebarPanel, String, Option<StatusLevel>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarPanel {
    Details,
    RecentActions,
}

impl SidebarPanel {
    pub const ALL: [Self; 2] = [Self::Details, Self::RecentActions];

    pub const fn index(self) -> usize {
        match self {
            Self::Details => 0,
            Self::RecentActions => 1,
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Details => "Workspace details",
            Self::RecentActions => "Recent actions",
        }
    }

    pub const fn default_label(self) -> &'static str {
        match self {
            Self::Details => "Open workspace details by default",
            Self::RecentActions => "Open recent actions by default",
        }
    }
}

impl SidebarRow {
    fn height(
        &self,
        workspaces: &[WorkspaceView],
        locations: &[Option<WorkspaceLocation>],
        scale: f32,
    ) -> f32 {
        (match self {
            Self::Workspace(i) => {
                workspaces
                    .get(*i)
                    .map_or(SIDEBAR_ROW_LOGICAL_HEIGHT, |workspace| {
                        workspace_card_height(workspace)
                            + if locations[*i].is_some() {
                                WORKSPACE_LOCATION_HEIGHT
                            } else {
                                0.
                            }
                    })
            }
            Self::Repository(_) => 24.,
            Self::Heading(_) => 20.,
            Self::Detail(..) => 16.,
            Self::RailActions => SIDEBAR_NEW_BTN_LOGICAL_HEIGHT,
            Self::Recap(_) | Self::PanelLine(..) => 17.,
            Self::Disclosure(..) => 27.,
        }) * scale
    }
}

pub(crate) fn workspace_card_height(ws: &WorkspaceView) -> f32 {
    SIDEBAR_ROW_LOGICAL_HEIGHT
        + if ws.external_statuses.is_empty() {
            0.
        } else {
            WORKSPACE_PUBLISHER_BADGE_HEIGHT
        }
        + if workspace_publisher_detail(ws).is_some() {
            20.
        } else {
            0.
        }
}

pub(crate) const WORKSPACE_PUBLISHER_BADGE_HEIGHT: f32 = 20.;
pub(crate) const WORKSPACE_LOCATION_HEIGHT: f32 = 16.;

pub fn docker_health_counts(containers: &[ContainerHealth]) -> Option<(usize, usize)> {
    let total = containers.len();
    if total == 0 {
        return None;
    }
    let up = containers
        .iter()
        .filter(|container| {
            container.state.eq_ignore_ascii_case("running")
                && container.health.as_deref() != Some("unhealthy")
        })
        .count();
    Some((up, total))
}

pub fn workspace_publisher_statuses(workspace: &WorkspaceView) -> &[ExternalStatus] {
    &workspace.external_statuses[workspace.external_statuses.len().saturating_sub(2)..]
}

pub fn workspace_publisher_detail(workspace: &WorkspaceView) -> Option<(&str, &str)> {
    workspace.external_statuses.iter().rev().find_map(|status| {
        let detail = status.detail.as_deref()?.trim();
        (!detail.is_empty()).then_some((status.source.as_str(), detail))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WorkspaceLocation {
    pub text: String,
    pub short_id: String,
}

fn workspace_namesakes<'a>(
    workspace: &'a WorkspaceView,
    workspaces: &'a [WorkspaceView],
) -> impl Iterator<Item = &'a WorkspaceView> + Clone {
    workspaces
        .iter()
        .filter(|other| other.id != workspace.id && other.name == workspace.name)
}

pub fn workspace_display_label(workspace: &WorkspaceView, workspaces: &[WorkspaceView]) -> String {
    let mut namesakes = workspace_namesakes(workspace, workspaces).peekable();
    if namesakes.peek().is_none() {
        return workspace.name.clone();
    }
    let mut label = format!("{} · {}", workspace.name, workspace.root_dir.display());
    if namesakes.any(|other| other.root_dir == workspace.root_dir) {
        label.push_str(&format!(" · {}", workspace.id));
    }
    label
}

fn workspace_location(
    workspace: &WorkspaceView,
    workspaces: &[WorkspaceView],
) -> Option<WorkspaceLocation> {
    let namesakes: Vec<_> = workspace_namesakes(workspace, workspaces).collect();
    if namesakes.is_empty() {
        return None;
    }
    let id = workspace.id.0.simple().to_string();
    let other_ids: Vec<_> = namesakes
        .iter()
        .map(|other| other.id.0.simple().to_string())
        .collect();
    let length = (8..=id.len())
        .find(|&length| {
            other_ids
                .iter()
                .all(|other| !other.starts_with(&id[..length]))
        })
        .unwrap_or(id.len());
    let short_id = format!("#{}", &id[..length]);
    let suffix = if namesakes
        .iter()
        .any(|other| other.root_dir == workspace.root_dir)
    {
        None
    } else {
        Some(
            path_suffixes(&workspace.root_dir)
                .find(|suffix| {
                    namesakes
                        .iter()
                        .all(|other| !other.root_dir.ends_with(suffix))
                })
                .unwrap_or(&workspace.root_dir),
        )
    };
    let text = suffix.map_or_else(
        || short_id.clone(),
        |suffix| {
            let path = suffix.display();
            if path.to_string().chars().count() > 24 {
                format!("{short_id} · {path}")
            } else {
                path.to_string()
            }
        },
    );
    Some(WorkspaceLocation { text, short_id })
}

pub struct WorkspaceRailStatus {
    pub label: String,
    pub agent: Option<AgentState>,
    pub terminal: Option<PaneStatus>,
}

pub fn workspace_rail_status(state: &AppState, ws: &WorkspaceView) -> WorkspaceRailStatus {
    let agent = state.workspace_agent_state(ws);
    let terminal = state
        .workspace_panes(ws)
        .rfind(|pane| pane.role == PaneRole::Agent)
        .map(|p| p.status);
    let label = match agent {
        Some(AgentState::WaitingForApproval) => "Needs reply",
        Some(AgentState::Thinking) => "Thinking",
        Some(AgentState::Idle) => "Idle",
        Some(AgentState::Error) => "Error",
        None => match terminal {
            Some(PaneStatus::Starting) => "Starting",
            Some(PaneStatus::Idle) => "Idle",
            Some(PaneStatus::Busy) => "Busy",
            Some(PaneStatus::Exited { .. }) => "Exited",
            None => "No Agent terminal",
        },
    };
    let ports = ws
        .bound_ports
        .iter()
        .map(|port| port.host_port)
        .collect::<HashSet<_>>()
        .len();
    let label = match ports {
        0 => label.to_owned(),
        1 => format!("{label} · 1 port"),
        n => format!("{label} · {n} ports"),
    };
    WorkspaceRailStatus {
        label,
        agent,
        terminal,
    }
}

/// Formats compact git status indicators (`*`, `↑n`, `↓n`).
pub fn format_git_status_suffix(gs: &GitWorkspaceStatus) -> String {
    let mut parts = String::new();
    if gs.dirty {
        parts.push('*');
    }
    if gs.ahead > 0 {
        if !parts.is_empty() {
            parts.push(' ');
        }
        parts.push_str(&format!("↑{}", gs.ahead));
    }
    if gs.behind > 0 {
        if !parts.is_empty() {
            parts.push(' ');
        }
        parts.push_str(&format!("↓{}", gs.behind));
    }
    parts
}

pub fn workspace_branch_label(ws: &WorkspaceView) -> Option<String> {
    let mut label = match (&ws.git_branch, ws.slot_index > 0) {
        (Some(branch), true) => format!("wt{} · {branch}", ws.slot_index),
        (Some(branch), false) => branch.clone(),
        (None, true) => format!("wt{}", ws.slot_index),
        (None, false) => return None,
    };
    if let Some(ref git) = ws.git_status {
        let suffix = format_git_status_suffix(git);
        if !suffix.is_empty() {
            label.push(' ');
            label.push_str(&suffix);
        }
    }
    Some(label)
}

/// Descriptive rows shared by the sidebar and the accessible workspace description.
pub fn workspace_details(ws: &WorkspaceView) -> Vec<SidebarRow> {
    let mut rows = Vec::new();
    for tools in ws.project.tools.chunks(2) {
        rows.push(SidebarRow::Detail(tools.join(" · "), None));
    }
    if let Some(manifest) = &ws.manifest {
        for widget in &manifest.sidebar_widgets {
            rows.push(SidebarRow::Heading(widget.title.clone()));
            for key in &widget.statuses {
                let source = format!("{}.{key}", widget.provider);
                let value = ws.external_statuses.iter().find(|s| s.source == source);
                let label = value.map_or("No report", |s| &s.label);
                rows.push(SidebarRow::Detail(
                    format!("{key} · {label}"),
                    value.map(|s| s.level),
                ));
            }
        }
    }
    rows
}

/// The same rows and physical rectangles drive keyboard paging, pointer selection and painting.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarContent {
    pub rows: Vec<SidebarRow>,
    pub(crate) locations: Vec<Option<WorkspaceLocation>>,
    pub visible: Range<usize>,
    pub rects: Vec<Rect>,
    pub arrows: Option<(Rect, Rect)>,
    pub scrollbar: Option<(Rect, Rect)>,
    row_offsets: Vec<f32>,
    scale: f32,
    pub viewport: Rect,
    pub scroll_offset: f32,
    pub max_scroll: f32,
    pub new_workspace: Rect,
    pub new_worktree: Rect,
}

/// First-seen repository order, with daemon order preserved inside each group.
pub(crate) fn repository_groups(workspaces: &[WorkspaceView]) -> Vec<(Option<&Path>, Vec<usize>)> {
    let mut groups: Vec<(Option<&Path>, Vec<usize>)> = Vec::new();
    let mut by_repo: HashMap<Option<&Path>, usize> = HashMap::new();
    for (i, ws) in workspaces.iter().enumerate() {
        let repo = ws.project.repository.as_deref();
        if let Some(group) = by_repo.get(&repo) {
            groups[*group].1.push(i);
        } else {
            by_repo.insert(repo, groups.len());
            groups.push((repo, vec![i]));
        }
    }
    groups
}

/// Parent prefixes are removed in order, yielding the basename first.
pub(crate) fn path_suffixes(path: &Path) -> impl Iterator<Item = &Path> {
    path.ancestors()
        .skip(1)
        .filter_map(move |ancestor| path.strip_prefix(ancestor).ok())
}

fn repository_label(path: &Path, suffix_counts: &HashMap<&Path, usize>) -> String {
    let suffix = path_suffixes(path)
        .find(|suffix| suffix_counts.get(suffix) == Some(&1))
        .unwrap_or(path);
    match suffix.to_str() {
        Some(text) if !text.starts_with('"') && !text.chars().any(char::is_control) => text.into(),
        // The quoted OS representation keeps non-Unicode and control bytes distinguishable.
        _ => format!("{:?}", suffix.as_os_str()),
    }
}

impl SidebarContent {
    pub fn for_workspaces(
        workspaces: &[WorkspaceView],
        sidebar: Rect,
        scroll: f32,
        scale: f32,
    ) -> Self {
        Self::layout(
            Self::workspace_rows(workspaces),
            workspaces,
            sidebar,
            scroll,
            scale,
        )
    }

    pub fn for_workbench(state: &AppState, sidebar: Rect, scale: f32, recent: Vec<String>) -> Self {
        let mut rows = Self::workspace_rows(&state.workspaces);
        if let Some(workspace) = state.active_workspace() {
            rows.push(SidebarRow::RailActions);
            Self::append_services(&mut rows, workspace, state.connection);
            let recap = state.recap_rows(workspace);
            let recap_label = if recap.iter().any(|entry| entry.pane.is_some()) {
                if cfg!(target_os = "macos") {
                    "Since you left · ⌘⇧Y"
                } else {
                    "Since you left · Ctrl+Shift+Y"
                }
            } else {
                "Since you left"
            };
            rows.push(SidebarRow::Heading(recap_label.into()));
            rows.extend(recap.into_iter().map(SidebarRow::Recap));
            for panel in SidebarPanel::ALL {
                let open = state.sidebar_panels[panel.index()];
                rows.push(SidebarRow::Disclosure(panel, open));
                if open {
                    match panel {
                        SidebarPanel::Details => Self::append_details(&mut rows, workspace),
                        SidebarPanel::RecentActions if recent.is_empty() => {
                            rows.push(SidebarRow::PanelLine(
                                panel,
                                "No recent actions.".into(),
                                None,
                            ));
                        }
                        SidebarPanel::RecentActions => rows.extend(
                            recent
                                .iter()
                                .cloned()
                                .map(|text| SidebarRow::PanelLine(panel, text, None)),
                        ),
                    }
                }
            }
        }
        Self::layout(
            rows,
            &state.workspaces,
            sidebar,
            state.sidebar_scroll,
            scale,
        )
    }

    fn append_services(
        rows: &mut Vec<SidebarRow>,
        workspace: &WorkspaceView,
        connection: crate::state::ConnectionState,
    ) {
        let heading = if connection == crate::state::ConnectionState::Connected {
            "Workspace services"
        } else {
            "Last known services"
        };
        rows.push(SidebarRow::Heading(heading.into()));
        for container in &workspace.containers {
            let name = container.service.as_ref().unwrap_or(&container.name);
            let status = container.health.as_ref().unwrap_or(&container.state);
            rows.push(SidebarRow::Detail(format!("{name} · {status}"), None));
        }
        for port in &workspace.bound_ports {
            let name = port.service.as_deref().unwrap_or("Port");
            rows.push(SidebarRow::Detail(
                format!("{name} · bound :{}", port.host_port),
                None,
            ));
        }
        if workspace.containers.is_empty() && workspace.bound_ports.is_empty() {
            rows.push(SidebarRow::Detail("No service observations".into(), None));
        }
    }

    fn append_details(rows: &mut Vec<SidebarRow>, workspace: &WorkspaceView) {
        let mut add =
            |text, level| rows.push(SidebarRow::PanelLine(SidebarPanel::Details, text, level));
        add(format!("Folder · {}", workspace.root_dir.display()), None);
        if let Some(repository) = &workspace.project.repository {
            add(format!("Repository · {}", repository.display()), None);
        }
        if let Some(branch) = &workspace.git_branch {
            let mut line = format!("Git · {branch}");
            if let Some(git) = &workspace.git_status {
                if git.dirty {
                    line.push_str(" · Local changes");
                }
                if git.ahead > 0 {
                    line.push_str(&format!(" · Ahead {}", git.ahead));
                }
                if git.behind > 0 {
                    line.push_str(&format!(" · Behind {}", git.behind));
                }
            }
            add(line, None);
        }
        for tools in workspace.project.tools.chunks(2) {
            add(tools.join(" · "), None);
        }
        let mut grouped = HashSet::new();
        if let Some(manifest) = &workspace.manifest {
            for widget in &manifest.sidebar_widgets {
                add(widget.title.clone(), None);
                for key in &widget.statuses {
                    let source = format!("{}.{key}", widget.provider);
                    let status = workspace
                        .external_statuses
                        .iter()
                        .find(|status| status.source == source);
                    if let Some(status) = status {
                        grouped.insert(status.source.as_str());
                        add(
                            format!("{key} · {}", status_with_detail(status)),
                            Some(status.level),
                        );
                    } else {
                        add(format!("{key} · No report"), None);
                    }
                }
            }
        }
        for status in &workspace.external_statuses {
            if !grouped.contains(status.source.as_str()) {
                add(status_with_detail(status), Some(status.level));
            }
        }
    }

    fn workspace_rows(workspaces: &[WorkspaceView]) -> Vec<SidebarRow> {
        let groups = repository_groups(workspaces);
        let mut suffix_counts = HashMap::new();
        for path in groups.iter().filter_map(|(path, _)| *path) {
            for suffix in path_suffixes(path) {
                *suffix_counts.entry(suffix).or_insert(0) += 1;
            }
        }
        let has_repository = groups.iter().any(|(repo, _)| repo.is_some());
        let mut rows = Vec::new();
        for (repo, indices) in groups {
            if let Some(repo) = repo {
                let label = repository_label(repo, &suffix_counts);
                if workspaces.len() > 1 || workspaces[indices[0]].name != label {
                    rows.push(SidebarRow::Repository(label));
                }
            } else if has_repository {
                rows.push(SidebarRow::Repository("Other workspaces".into()));
            }
            for index in indices {
                let ws = &workspaces[index];
                rows.push(SidebarRow::Workspace(index));
                rows.extend(workspace_details(ws));
            }
        }
        rows
    }

    pub fn plain(count: usize, sidebar: Rect, first: usize, scale: f32) -> Self {
        Self::layout(
            (0..count).map(SidebarRow::Workspace).collect(),
            &[],
            sidebar,
            first as f32 * (SIDEBAR_ROW_LOGICAL_HEIGHT + crate::layout::SIDEBAR_ROW_LOGICAL_GAP),
            scale,
        )
    }

    pub fn scrollbar_hit(&self, x: f32, y: f32, scale: f32) -> bool {
        self.scrollbar.is_some_and(|(track, _)| {
            let gutter = SCROLLBAR_GUTTER * LayoutMetrics::for_scale(scale).scale_factor;
            Rect::new(track.x - gutter / 2., track.y, gutter, track.height).contains(x, y)
        })
    }

    pub fn page_height(&self) -> f32 {
        self.viewport.height / self.scale
    }

    pub fn reveal(&self, row: usize) -> f32 {
        let start = self.row_offsets[row] / self.scale;
        let end = self.row_offsets[row + 1] / self.scale;
        let page = self.page_height();
        let offset = self.scroll_offset.clamp((end - page).min(start), start);
        offset.clamp(0., self.max_scroll)
    }

    fn layout(
        rows: Vec<SidebarRow>,
        workspaces: &[WorkspaceView],
        sidebar: Rect,
        scroll: f32,
        scale: f32,
    ) -> Self {
        let mut names = HashMap::new();
        for workspace in workspaces {
            *names.entry(workspace.name.as_str()).or_insert(0) += 1;
        }
        let locations: Vec<_> = workspaces
            .iter()
            .map(|workspace| {
                (names[workspace.name.as_str()] > 1)
                    .then(|| workspace_location(workspace, workspaces))
                    .flatten()
            })
            .collect();
        let m = LayoutMetrics::for_scale(scale);
        let scale = m.scale_factor;
        let top = sidebar.y + m.sidebar_header_height;
        let limit = sidebar.bottom() - m.sidebar_pad - m.sidebar_new_btn_height - m.sidebar_row_gap;
        let available = (limit - top).max(0.);
        let row_sizes: Vec<_> = rows
            .iter()
            .map(|row| {
                let gap = if matches!(row, SidebarRow::Repository(_)) {
                    0.
                } else {
                    m.sidebar_row_gap
                };
                (row.height(workspaces, &locations, scale), gap)
            })
            .collect();
        let mut row_offsets = Vec::with_capacity(rows.len() + 1);
        row_offsets.push(0.);
        for (height, gap) in &row_sizes {
            row_offsets.push(row_offsets.last().unwrap() + height + gap);
        }
        let content_height = row_offsets[rows.len()];
        let max_scroll = (content_height - available).max(0.);
        let offset = (scroll * scale).clamp(0., max_scroll);
        let viewport = Rect::new(sidebar.x, top, sidebar.width, available);
        let scrollbar =
            (max_scroll > 0. && available > 0. && sidebar.width >= SCROLLBAR_GUTTER * scale)
                .then(|| vertical_scrollbar(viewport, scale, content_height, offset / max_scroll));
        let trailing_pad = if scrollbar.is_some() {
            m.sidebar_pad.max(SCROLLBAR_GUTTER * scale)
        } else {
            m.sidebar_pad
        };
        let mut first = row_offsets
            .partition_point(|position| *position <= offset)
            .saturating_sub(1)
            .min(rows.len());
        if let Some((height, _)) = row_sizes.get(first)
            && row_offsets[first] + height <= offset
        {
            first += 1;
        }
        let mut rects = Vec::new();
        let mut bottom = top;
        if available > 0. {
            for index in first..rows.len() {
                let (height, gap) = row_sizes[index];
                let y = top + row_offsets[index] - offset;
                if y >= limit {
                    break;
                }
                let rect = Rect::new(
                    sidebar.x + m.sidebar_pad,
                    y,
                    (sidebar.width - m.sidebar_pad - trailing_pad).max(0.),
                    height,
                );
                rects.push(rect);
                bottom = rect.bottom() + gap;
            }
        }
        let visible = first..first + rects.len();
        let arrows = (max_scroll > 0.)
            .then(|| SidebarList::new(sidebar, usize::MAX, 0, scale).arrows)
            .flatten();
        let footer_rows = if max_scroll > 0. {
            usize::MAX
        } else {
            rows.len()
        };
        let mut new_workspace = sidebar_new_workspace_rect(sidebar, footer_rows, scale);
        let mut new_worktree = sidebar_new_worktree_rect(sidebar, footer_rows, scale);
        if let Some((_, rect)) = rows[visible.clone()]
            .iter()
            .zip(&rects)
            .find(|(row, rect)| {
                matches!(row, SidebarRow::RailActions)
                    && rect.height >= m.sidebar_new_btn_height
                    && rect.y >= viewport.y
                    && rect.bottom() <= viewport.bottom()
            })
        {
            new_workspace.y = rect.y;
            new_worktree.y = rect.y;
        } else if visible.end == rows.len() && max_scroll == 0. {
            new_workspace.y = new_workspace.y.min(bottom);
            new_worktree.y = new_workspace.y;
        }
        Self {
            rows,
            locations,
            visible,
            rects,
            arrows,
            scrollbar,
            row_offsets,
            scale,
            viewport,
            scroll_offset: offset / scale,
            max_scroll: max_scroll / scale,
            new_workspace,
            new_worktree,
        }
    }
}

fn status_with_detail(status: &ExternalStatus) -> String {
    status
        .detail
        .as_ref()
        .filter(|detail| !detail.is_empty())
        .map_or_else(
            || status.label.clone(),
            |detail| format!("{} · {detail}", status.label),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_grouped_sidebar_keeps_a_workspace_card_below_its_heading() {
        for scale in [1., 2.] {
            let sidebar = Rect::new(0., 0., 240. * scale, 134. * scale);
            let list = SidebarContent::layout(
                vec![
                    SidebarRow::Heading("Repository".into()),
                    SidebarRow::Workspace(0),
                ],
                &[],
                sidebar,
                0.,
                scale,
            );
            assert_eq!(list.visible, 0..2);
            let [heading, card] = list.rects.as_slice() else {
                panic!("expected a heading and a workspace card");
            };
            assert!(heading.bottom() < card.y);
            let visible = card.intersection(list.viewport).unwrap();
            assert!(visible.height >= crate::layout::HEADER_LOGICAL_HEIGHT * scale);
            assert!(visible.height < card.height);
            assert!(visible.bottom() < list.new_workspace.y);
        }
    }

    fn labels(paths: &[&Path]) -> Vec<String> {
        let mut counts = HashMap::new();
        for path in paths {
            for suffix in path_suffixes(path) {
                *counts.entry(suffix).or_insert(0) += 1;
            }
        }
        paths
            .iter()
            .map(|path| repository_label(path, &counts))
            .collect()
    }

    #[test]
    fn headings_use_the_shortest_distinguishing_suffix_even_for_nested_names() {
        let first = Path::new("/a/long/common/prefix/one/api");
        let second = Path::new("/a/long/common/prefix/two/api");
        let nested = Path::new("/one/api");
        let single = Path::new("/a/long/common/prefix/cli");
        let displayed = labels(&[first, second, nested, single]);
        assert_eq!(Path::new(&displayed[0]), Path::new("prefix/one/api"));
        assert_eq!(Path::new(&displayed[1]), Path::new("two/api"));
        assert_eq!(Path::new(&displayed[2]), nested);
        assert_eq!(displayed[3], "cli");
    }

    #[cfg(unix)]
    #[test]
    fn headings_preserve_distinct_non_unicode_names() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let a = Path::new(OsStr::from_bytes(b"/src/alpha-\xfe"));
        let b = Path::new(OsStr::from_bytes(b"/src/alpha-\xff"));
        let displayed = labels(&[a, b]);
        assert_ne!(displayed[0], displayed[1]);
        assert!(
            displayed
                .iter()
                .all(|s| s.contains("alpha-") && !s.contains('�'))
        );
    }
}
