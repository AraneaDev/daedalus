use crate::geometry::{Rect, SCROLLBAR_GUTTER, vertical_scrollbar};
use crate::layout_metrics::{
    LayoutMetrics, SIDEBAR_NEW_BTN_LOGICAL_HEIGHT, SIDEBAR_ROW_LOGICAL_HEIGHT,
};
use crate::sidebar_geometry::{SidebarList, sidebar_new_workspace_rect, sidebar_new_worktree_rect};
pub use crate::sidebar_panel::SidebarPanel;
use crate::state::{AppState, WorkspaceView};
pub(crate) use crate::text_edit::path_suffixes;
pub use crate::workspace_labels::workspace_display_label;
pub(crate) use crate::workspace_labels::{repository_groups, workspace_namesakes};
use daedalus_proto::{ExternalStatus, StatusLevel};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum SidebarRow {
    Machine(String, crate::machines::RailTarget),
    Workspace(usize),
    Repository(String),
    Heading(String),
    Detail(String, Option<StatusLevel>),
    RailActions,
    AgentTeam(crate::state::inbox::InboxPane, String, bool),
    Agent(crate::state::inbox::InboxPane, String, String),
    Recap(crate::recap::RecapEntry),
    Disclosure(SidebarPanel, bool),
    PanelLine(SidebarPanel, String, Option<StatusLevel>),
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
            Self::Machine(..) | Self::Repository(_) => 24.,
            Self::Heading(_) => 20.,
            Self::Detail(..) => 16.,
            Self::RailActions => SIDEBAR_NEW_BTN_LOGICAL_HEIGHT,
            Self::Recap(_) | Self::PanelLine(..) => 17.,
            Self::AgentTeam(..) | Self::Disclosure(..) => 27.,
            Self::Agent(..) => 36.,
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

pub fn workspace_publisher_statuses(workspace: &WorkspaceView) -> &[ExternalStatus] {
    &workspace.external_statuses[workspace.external_statuses.len().saturating_sub(2)..]
}

pub fn status_scope_prefix(status: &ExternalStatus) -> String {
    match status.pane_id {
        Some(id) => format!("Pane {} · ", &id.0.to_string()[..8]),
        None if status.sequence.is_some() => "Workspace · ".into(),
        None => String::new(),
    }
}

pub fn workspace_publisher_detail(workspace: &WorkspaceView) -> Option<(&ExternalStatus, &str)> {
    workspace.external_statuses.iter().rev().find_map(|status| {
        let detail = status.detail.as_deref()?.trim();
        (!detail.is_empty()).then_some((status, detail))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WorkspaceLocation {
    pub text: String,
    pub short_id: String,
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
                let mut matches = ws
                    .external_statuses
                    .iter()
                    .filter(|s| s.source == source)
                    .peekable();
                if matches.peek().is_none() {
                    rows.push(SidebarRow::Detail(format!("{key} · No report"), None));
                }
                for status in matches {
                    rows.push(SidebarRow::Detail(
                        format!("{key} · {}{}", status_scope_prefix(status), status.label),
                        Some(status.level),
                    ));
                }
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
            Self::workspace_rows(workspaces, repository_groups(workspaces)),
            workspaces,
            sidebar,
            scroll,
            scale,
        )
    }

    pub fn for_workbench(state: &AppState, sidebar: Rect, scale: f32, recent: Vec<String>) -> Self {
        let mut rows = Self::workspace_rows(&state.workspaces, state.sidebar_groups());
        if !state.machine_rail.is_empty() {
            rows.insert(0, SidebarRow::Heading(state.inbox.machine_name.clone()));
            rows.extend(
                state
                    .machine_rail
                    .iter()
                    .map(|(name, target)| match target {
                        Some(target) => SidebarRow::Machine(name.clone(), *target),
                        None => SidebarRow::Heading(name.clone()),
                    }),
            );
        }
        rows.extend(state.plugin_panels.iter().cloned().map(SidebarRow::Heading));
        if let Some(workspace) = state.active_workspace() {
            rows.push(SidebarRow::RailActions);
            let groups = state.agent_rail();
            if !groups.is_empty() {
                rows.push(SidebarRow::Heading("Agents".into()));
            }
            for group in groups {
                if group.rows.len() > 1 {
                    rows.push(SidebarRow::AgentTeam(
                        group.root.target.clone(),
                        format!("{} unseen · {}", group.unseen, group.root.name),
                        !group.collapsed,
                    ));
                }
                for agent in group.visible() {
                    let star = if agent.pinned { "★ " } else { "" };
                    let status = agent.target.status.header_label();
                    rows.push(SidebarRow::Agent(
                        agent.target.clone(),
                        format!("{status} · {star}{}", agent.name),
                        agent.detail.clone(),
                    ));
                }
            }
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
                let open = state.sidebar.panels[panel.index()];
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
            state.sidebar.scroll,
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
                    let mut matches = workspace
                        .external_statuses
                        .iter()
                        .filter(|s| s.source == source)
                        .peekable();
                    if matches.peek().is_none() {
                        add(format!("{key} · No report"), None);
                    }
                    for status in matches {
                        grouped.insert(status.source.as_str());
                        add(
                            format!("{key} · {}", status_with_detail(status)),
                            Some(status.level),
                        );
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

    fn workspace_rows(
        workspaces: &[WorkspaceView],
        groups: Vec<(Option<&Path>, Vec<usize>)>,
    ) -> Vec<SidebarRow> {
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
            first as f32
                * (SIDEBAR_ROW_LOGICAL_HEIGHT + crate::layout_metrics::SIDEBAR_ROW_LOGICAL_GAP),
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
    status_scope_prefix(status)
        + &status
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
            assert!(visible.height >= crate::layout_metrics::HEADER_LOGICAL_HEIGHT * scale);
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
