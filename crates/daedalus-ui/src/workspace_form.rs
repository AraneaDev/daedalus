mod fields;
mod layout;

use daedalus_proto::RecentProject;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use winit::keyboard::{Key, ModifiersState, NamedKey};

#[derive(Debug, PartialEq, Eq)]
pub enum WorkspaceFormAction {
    None,
    Cancel,
    Save { name: String, folder: PathBuf },
    CreateOnly { name: String, folder: PathBuf },
    Reopen(RecentProject),
    RefreshRecent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Control {
    Recent(usize),
    RetryRecent,
    Name,
    #[default]
    Folder,
    Cancel,
    CreateOnly,
    Save,
}

const FIELDS: [Control; 2] = [Control::Folder, Control::Name];
const ACTIONS: [Control; 3] = [Control::Cancel, Control::CreateOnly, Control::Save];

static NEXT_RECENT_ROW: AtomicU64 = AtomicU64::new(0);

pub(crate) fn relative_time(then: u64, now: u64) -> String {
    let age = now.saturating_sub(then);
    let count = |n: u64, unit: &str| {
        if n == 1 {
            format!("1 {unit} ago")
        } else {
            format!("{n} {unit}s ago")
        }
    };
    match age {
        0..60 => "just now".into(),
        60..3_600 => count(age / 60, "minute"),
        3_600..86_400 => count(age / 3_600, "hour"),
        86_400..172_800 => "yesterday".into(),
        _ => count(age / 86_400, "day"),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RecentStatus {
    #[default]
    Idle,
    Loading,
    Failed,
}

#[derive(Clone, Debug, Default)]
pub struct WorkspaceForm {
    pub open: bool,
    pub error: Option<String>,
    pub focus: Control,
    session: u64,
    submitting: bool,
    name: String,
    folder: String,
    committed_project: Option<(String, String)>,
    cursor: usize,
    select_all: bool,
    recent: Vec<RecentProject>,
    recent_status: RecentStatus,
    recent_row_ids: Vec<u64>,
    recent_scroll: usize,
    /// Folders that are open as a workspace; they are never offered for reopening.
    open_roots: Vec<PathBuf>,
}

impl WorkspaceForm {
    pub fn begin(&mut self, folder: &Path) {
        let recent = std::mem::take(&mut self.recent);
        *self = Self {
            open: true,
            session: self.session.wrapping_add(1),
            folder: folder.to_string_lossy().into_owned(),
            open_roots: std::mem::take(&mut self.open_roots),
            ..Default::default()
        };
        self.set_recent(recent);
        self.set_focus(Control::Folder);
    }

    /// Records which folders are open as workspaces and drops their rows from the list now
    /// and from every list set later, so an open project is never reopened a second time.
    pub fn hide_open(&mut self, open_roots: Vec<PathBuf>) {
        self.open_roots = open_roots;
        self.set_recent(self.recent.clone());
    }

    /// Replaces the recent projects, most recent first.
    pub fn set_recent(&mut self, mut projects: Vec<RecentProject>) {
        let mut seen = HashSet::new();
        projects.retain(|project| {
            !self.open_roots.contains(&project.root_dir) && seen.insert(project.root_dir.clone())
        });
        let focused_root = match self.focus {
            Control::Recent(index) => self.recent.get(index).map(|project| &project.root_dir),
            _ => None,
        };
        let focus = focused_root.map(|root| {
            projects
                .iter()
                .position(|project| &project.root_dir == root)
                .map_or(Control::Folder, Control::Recent)
        });
        self.recent_row_ids = projects
            .iter()
            .map(|project| {
                self.recent
                    .iter()
                    .position(|old| old.root_dir == project.root_dir)
                    .map_or_else(
                        || NEXT_RECENT_ROW.fetch_add(1, Ordering::Relaxed),
                        |index| self.recent_row_ids[index],
                    )
            })
            .collect();
        self.recent = projects;
        self.scroll_recent(0);
        if let Some(focus) = focus {
            self.set_focus(focus);
        }
    }

    pub fn begin_recent_refresh(&mut self) -> bool {
        if self.recent_status == RecentStatus::Loading {
            return false;
        }
        if self.focus == Control::RetryRecent {
            self.set_focus(Control::Folder);
        }
        self.recent_status = RecentStatus::Loading;
        true
    }

    pub fn finish_recent_refresh(&mut self, session: u64, failed: bool) -> bool {
        if self.session != session || self.recent_status != RecentStatus::Loading {
            return false;
        }
        self.recent_status = if failed {
            RecentStatus::Failed
        } else {
            RecentStatus::Idle
        };
        true
    }

    pub fn recent_message(&self) -> Option<&'static str> {
        match self.recent_status {
            RecentStatus::Idle => None,
            RecentStatus::Loading => Some("Loading recent projects…"),
            RecentStatus::Failed => Some("Could not load recent projects."),
        }
    }

    pub fn recent_failed(&self) -> bool {
        self.recent_status == RecentStatus::Failed
    }

    pub fn ordered_controls(&self) -> Vec<Control> {
        FIELDS
            .into_iter()
            .chain(self.recent_failed().then_some(Control::RetryRecent))
            .chain((0..self.recent.len()).map(Control::Recent))
            .chain(ACTIONS)
            .collect()
    }

    pub fn heading(&self) -> &'static str {
        "New workspace"
    }

    /// One recent row with a project name, folder, and time last used.
    pub(crate) fn recent_label(&self, index: usize, columns: usize, now: u64) -> String {
        use crate::renderer::text::{truncate_left_with_ellipsis, truncate_right_with_ellipsis};
        use unicode_width::UnicodeWidthStr;
        let Some(project) = self.recent.get(index) else {
            return String::new();
        };
        let suffix = format!("   {}", relative_time(project.last_used, now));
        let other_folders = self
            .recent
            .iter()
            .filter(|other| other.name == project.name && other.root_dir != project.root_dir)
            .map(|other| other.root_dir.as_path());
        if other_folders.clone().next().is_some() {
            use crate::sidebar_content::path_suffixes;
            let folder = path_suffixes(&project.root_dir)
                .find(|candidate| {
                    !other_folders.clone().any(|other| {
                        other == *candidate || path_suffixes(other).any(|path| path == *candidate)
                    })
                })
                .unwrap_or(&project.root_dir);
            let available = columns.saturating_sub(3 + suffix.width());
            let name = truncate_right_with_ellipsis(&project.name, available / 2);
            let folder = truncate_right_with_ellipsis(
                &folder.to_string_lossy(),
                available.saturating_sub(name.width()),
            );
            return truncate_right_with_ellipsis(&format!("{name}   {folder}{suffix}"), columns);
        }
        let prefix = format!("{}   ", project.name);
        let folder = project.root_dir.to_string_lossy();
        let available = columns.saturating_sub(prefix.width() + suffix.width());
        let folder = truncate_left_with_ellipsis(&folder, available);
        truncate_right_with_ellipsis(&format!("{prefix}{folder}{suffix}"), columns)
    }

    pub fn recent(&self) -> &[RecentProject] {
        &self.recent
    }

    pub fn recent_row_id(&self, index: usize) -> u64 {
        self.recent_row_ids[index]
    }

    pub fn revisit(&mut self, folder: &Path, name: &str, created: bool) {
        self.begin(folder);
        self.name = name.into();
        if created {
            self.committed_project = Some((self.folder.clone(), name.into()));
        }
    }

    pub fn name_is_fixed(&self) -> bool {
        self.committed_project
            .as_ref()
            .is_some_and(|(folder, _)| Path::new(folder) == Path::new(&self.folder))
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    pub fn submitting(&self) -> bool {
        self.submitting
    }

    pub fn start_submission(&mut self) {
        self.error = None;
        self.set_focus(Control::Cancel);
        self.submitting = true;
    }

    pub fn is_current_submission(&self, session: u64) -> bool {
        self.open && self.session == session && self.submitting
    }

    pub fn finish_submission(&mut self, session: u64, error: Option<String>) -> bool {
        if self.session != session || !self.submitting {
            return false;
        }
        self.submitting = false;
        if !self.open {
            return false;
        }
        if let Some(error) = error {
            self.error = Some(error);
            self.set_focus(Control::Folder);
        } else {
            self.open = false;
        }
        true
    }

    pub fn enabled(&self, control: Control) -> bool {
        let available = match control {
            Control::Name => !self.name_is_fixed(),
            Control::Recent(i) => i < self.recent.len(),
            Control::RetryRecent => self.recent_failed(),
            _ => true,
        };
        available && (!self.submitting || control == Control::Cancel)
    }

    pub fn set_focus(&mut self, control: Control) {
        if !self.enabled(control) {
            return;
        }
        self.focus = control;
        if let Control::Recent(index) = control {
            self.reveal_recent(index);
        }
        self.cursor = self.value(self.focus).map_or(0, str::len);
        self.select_all = self.value(self.focus).is_some() && self.cursor > 0;
    }

    fn submit(&mut self, create_only: bool) -> WorkspaceFormAction {
        if self.folder.trim().is_empty() {
            self.set_focus(Control::Folder);
            self.error = Some("Enter the workspace folder.".into());
        } else {
            let name = if self.name.trim().is_empty() {
                self.folder
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|name| !name.is_empty() && *name != ".")
                    .unwrap_or("Workspace")
                    .into()
            } else {
                self.name.trim().into()
            };
            let folder = PathBuf::from(&self.folder);
            return if create_only {
                WorkspaceFormAction::CreateOnly { name, folder }
            } else {
                WorkspaceFormAction::Save { name, folder }
            };
        }
        WorkspaceFormAction::None
    }

    pub fn click(&mut self, x: f32, y: f32, w: f32, h: f32, dpi: f32) -> WorkspaceFormAction {
        let Some((control, _)) = self
            .controls(self.modal_rect(w, h, dpi))
            .into_iter()
            .find(|(_, rect)| rect.contains(x, y))
        else {
            return WorkspaceFormAction::None;
        };
        self.activate(control)
    }

    pub fn activate(&mut self, control: Control) -> WorkspaceFormAction {
        if !self.enabled(control) {
            return WorkspaceFormAction::None;
        }
        self.set_focus(control);
        match control {
            Control::Cancel => WorkspaceFormAction::Cancel,
            Control::Save => self.submit(false),
            Control::CreateOnly => self.submit(true),
            Control::Recent(i) => WorkspaceFormAction::Reopen(self.recent[i].clone()),
            Control::RetryRecent => WorkspaceFormAction::RefreshRecent,
            _ => WorkspaceFormAction::None,
        }
    }

    pub fn key(&mut self, key: &Key, mods: ModifiersState) -> WorkspaceFormAction {
        if self.submitting {
            return match key {
                Key::Named(NamedKey::Escape | NamedKey::Enter | NamedKey::Space) => {
                    WorkspaceFormAction::Cancel
                }
                _ => WorkspaceFormAction::None,
            };
        }
        match key {
            Key::Named(NamedKey::Escape) => return WorkspaceFormAction::Cancel,
            Key::Named(NamedKey::Enter) if self.focus == Control::Cancel => {
                return WorkspaceFormAction::Cancel;
            }
            Key::Named(NamedKey::Enter)
                if matches!(
                    self.focus,
                    Control::Recent(_) | Control::CreateOnly | Control::RetryRecent
                ) =>
            {
                return self.activate(self.focus);
            }
            Key::Named(NamedKey::Enter) => return self.submit(false),
            Key::Named(NamedKey::Space) => match self.focus {
                Control::Cancel => return WorkspaceFormAction::Cancel,
                Control::Save | Control::CreateOnly | Control::Recent(_) | Control::RetryRecent => {
                    return self.activate(self.focus);
                }
                Control::Name | Control::Folder => self.insert_text(" "),
            },
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                // Up and Down move within the recent list and stop at its ends.
                if let Control::Recent(i) = self.focus {
                    let last = self.recent.len().saturating_sub(1);
                    self.set_focus(Control::Recent(match key {
                        Key::Named(NamedKey::ArrowUp) => i.saturating_sub(1),
                        _ => (i + 1).min(last),
                    }));
                }
            }
            Key::Named(NamedKey::Tab) => {
                let order = self.ordered_controls();
                let i = order.iter().position(|c| *c == self.focus).unwrap_or(0);
                let step = if mods.shift_key() { order.len() - 1 } else { 1 };
                if let Some(control) = (1..=order.len())
                    .map(|offset| order[(i + offset * step) % order.len()])
                    .find(|control| self.enabled(*control))
                {
                    self.set_focus(control);
                }
            }
            _ => self.edit_key(key, mods),
        }
        WorkspaceFormAction::None
    }

    pub(crate) fn visible_label(&self, control: Control, columns: usize) -> String {
        let (label, text) = match control {
            Control::Name if self.name_is_fixed() => ("Workspace name", &self.name),
            Control::Name => ("Name (optional)", &self.name),
            Control::Folder => ("Folder", &self.folder),
            Control::Cancel if self.submitting => return "Dismiss".into(),
            Control::Cancel => return "Cancel".into(),
            Control::Save => return "Review setup".into(),
            Control::CreateOnly => return "Create only".into(),
            Control::Recent(i) => return self.recent_label(i, columns, unix_now()),
            Control::RetryRecent => return "Retry".into(),
        };
        if control == self.focus {
            crate::renderer::text::editable_label(label, text, self.cursor, columns)
        } else {
            format!("{label}   {text}")
        }
    }

    pub(crate) fn hint(&self) -> &str {
        if self.submitting {
            "Checking project on daemon host…"
        } else if let Some(error) = &self.error {
            error
        } else if self.select_all && self.value(self.focus).is_some_and(|text| !text.is_empty()) {
            "All text selected · Type to replace"
        } else if matches!(self.focus, Control::Recent(_)) {
            "Enter opens this project · Tab to move · Esc to cancel"
        } else {
            "Tab to move · Esc to cancel"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;

    #[test]
    fn returning_to_a_created_workspace_preserves_its_committed_name() {
        let mut form = WorkspaceForm::default();
        form.revisit(Path::new("/project"), "Existing", true);
        assert!(!form.enabled(Control::Name));
        form.set_value(Control::Name, "Duplicate");
        form.key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
        assert_eq!(form.focus, Control::Save);
        assert_eq!(
            form.activate(Control::Save),
            WorkspaceFormAction::Save {
                name: "Existing".into(),
                folder: "/project".into()
            }
        );
        form.set_value(Control::Folder, "/alternative");
        form.set_value(Control::Name, "Different");
        assert_eq!(form.value(Control::Name), Some("Different"));
        form.set_value(Control::Folder, "/project");
        assert_eq!(form.value(Control::Name), Some("Existing"));
        assert!(!form.enabled(Control::Name));
        form.revisit(Path::new("/project"), "Draft", false);
        assert!(form.enabled(Control::Name));
    }

    #[test]
    fn daemon_rejection_keeps_the_name_and_path_editable_for_retry() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/missing"));
        form.set_focus(Control::Name);
        form.insert_text("Review");
        form.start_submission();
        assert!(!form.enabled(Control::Save));
        assert_eq!(form.activate(Control::Save), WorkspaceFormAction::None);
        form.set_value(Control::Name, "replacement");
        assert!(form.finish_submission(form.session(), Some("Folder missing".into())));
        assert!(form.open && form.enabled(Control::Save));
        assert_eq!(form.hint(), "Folder missing");
        assert_eq!(form.focus, Control::Folder);
        assert_eq!(form.value(Control::Name), Some("Review"));
        assert_eq!(form.value(Control::Folder), Some("/missing"));
        form.insert_text("/corrected");
        assert_eq!(
            form.activate(Control::Save),
            WorkspaceFormAction::Save {
                name: "Review".into(),
                folder: "/corrected".into()
            }
        );
        form.start_submission();
        assert!(form.finish_submission(form.session(), None));
        assert!(!form.open);
    }

    #[test]
    fn a_dismissed_creation_request_cannot_close_the_next_draft() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/one"));
        let first = form.session();
        form.start_submission();
        assert_eq!(form.activate(Control::Cancel), WorkspaceFormAction::Cancel);
        form.open = false;
        form.begin(Path::new("/two"));
        form.start_submission();
        assert!(!form.finish_submission(first, None));
        assert!(form.open && form.submitting());
        assert_eq!(form.value(Control::Folder), Some("/two"));
    }

    #[test]
    fn keyboard_creates_named_workspace_and_replaces_prefilled_folder() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/initial"));
        let mods = ModifiersState::empty();
        assert_eq!(
            form.key(&Key::Named(NamedKey::Enter), mods),
            WorkspaceFormAction::Save {
                name: "initial".into(),
                folder: "/initial".into()
            }
        );
        form.insert_text("/chosen folder");
        form.key(&Key::Named(NamedKey::Tab), mods);
        form.insert_text("Project");
        assert_eq!(
            form.key(&Key::Named(NamedKey::Enter), mods),
            WorkspaceFormAction::Save {
                name: "Project".into(),
                folder: "/chosen folder".into()
            }
        );
    }

    #[test]
    fn narrow_field_keeps_its_label_and_caret_visible_on_long_paths() {
        use unicode_width::UnicodeWidthStr;
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/worktrees/very-long-project/日本語/é"));
        form.set_focus(Control::Folder);
        assert!(form.hint().contains("All text selected"));
        form.key(&Key::Named(NamedKey::End), ModifiersState::empty());
        let end = form.visible_label(Control::Folder, 20);
        assert!(end.starts_with("Folder   …") && end.ends_with("é│"));
        assert!(end.width() <= 20);
        form.key(&Key::Named(NamedKey::Home), ModifiersState::empty());
        let start = form.visible_label(Control::Folder, 20);
        assert!(start.starts_with("Folder   │/work") && start.ends_with('…'));
        assert!(start.width() <= 20);
    }

    #[test]
    fn space_enters_text_and_activates_focused_buttons() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("."));
        form.set_focus(Control::Name);
        form.insert_text("My");
        let space = Key::Named(NamedKey::Space);
        form.key(&space, ModifiersState::empty());
        form.insert_text("project");
        form.set_focus(Control::Save);
        assert_eq!(
            form.key(&space, ModifiersState::empty()),
            WorkspaceFormAction::Save {
                name: "My project".into(),
                folder: PathBuf::from("."),
            }
        );
        form.set_focus(Control::Cancel);
        assert_eq!(
            form.key(&space, ModifiersState::empty()),
            WorkspaceFormAction::Cancel
        );
    }

    fn project(name: &str, root: &str, last_used: u64) -> RecentProject {
        RecentProject {
            name: name.into(),
            root_dir: root.into(),
            last_used,
            has_setup: true,
        }
    }

    fn two_projects() -> Vec<RecentProject> {
        vec![
            project("daedalus", "/home/tim/daedalus", 1_000),
            project("notes", "/home/tim/notes", 500),
        ]
    }

    #[test]
    fn focus_order_follows_the_folder_first_layout_through_recent_projects() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        form.set_recent(two_projects());
        let modal = form.modal_rect(800.0, 600.0, 1.0);
        let order: Vec<_> = form.controls(modal).into_iter().map(|(c, _)| c).collect();
        assert_eq!(
            order,
            [
                Control::Folder,
                Control::Name,
                Control::Recent(0),
                Control::Recent(1),
                Control::Cancel,
                Control::CreateOnly,
                Control::Save
            ]
        );
        let rects: Vec<_> = form.controls(modal).into_iter().map(|(_, r)| r).collect();
        assert!(
            rects[..5]
                .windows(2)
                .all(|pair| pair[0].bottom() <= pair[1].y)
        );
        let mods = ModifiersState::empty();
        assert_eq!(form.focus, Control::Folder);
        form.key(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT);
        assert_eq!(form.focus, Control::Save);
        form.key(&Key::Named(NamedKey::Tab), mods);
        assert_eq!(form.focus, Control::Folder);
        form.key(&Key::Named(NamedKey::Tab), mods);
        assert_eq!(form.focus, Control::Name);
        form.key(&Key::Named(NamedKey::Tab), mods);
        assert_eq!(form.focus, Control::Recent(0));
        form.key(&Key::Named(NamedKey::ArrowUp), mods);
        assert_eq!(form.focus, Control::Recent(0));
        form.key(&Key::Named(NamedKey::ArrowDown), mods);
        assert_eq!(form.focus, Control::Recent(1));
        form.key(&Key::Named(NamedKey::ArrowDown), mods);
        assert_eq!(form.focus, Control::Recent(1));
        form.key(&Key::Named(NamedKey::ArrowUp), mods);
        assert_eq!(form.focus, Control::Recent(0));
        form.insert_text("typed");
        assert_eq!(form.value(Control::Name), Some(""));
        form.key(&Key::Named(NamedKey::ArrowDown), mods);
        form.key(&Key::Named(NamedKey::Tab), mods);
        assert_eq!(form.focus, Control::Cancel);
        // A refreshed, shorter list never leaves focus on a row that is gone.
        form.set_focus(Control::Recent(1));
        form.set_recent(two_projects()[..1].to_vec());
        assert_eq!(form.focus, Control::Folder);
        form.set_recent(Vec::new());
        assert_eq!(form.focus, Control::Folder);
    }

    #[test]
    fn recent_projects_reveal_older_rows_without_moving_the_form_actions() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        let projects: Vec<_> = (0..8)
            .map(|i| project(&format!("Project {i}"), &format!("/projects/{i}"), 100 - i))
            .collect();
        form.set_recent(projects.clone());
        assert_eq!(form.recent(), projects.as_slice());
        let modal = form.modal_rect(800., 600., 1.);
        let last = Control::Recent(7);
        let rect = |form: &WorkspaceForm, control| {
            form.controls(modal)
                .into_iter()
                .find_map(|(candidate, rect)| (candidate == control).then_some(rect))
        };
        let save = rect(&form, Control::Save).unwrap();
        assert_eq!(
            rect(&form, Control::Recent(0)).unwrap().height,
            crate::layout::BUTTON_HEIGHT,
        );
        assert_eq!(
            rect(&form, Control::Folder).unwrap().height,
            crate::layout::FIELD_HEIGHT,
        );
        assert!(rect(&form, last).is_none());
        form.set_focus(Control::Recent(0));
        for _ in 0..7 {
            form.key(&Key::Named(NamedKey::ArrowDown), ModifiersState::empty());
        }
        assert_eq!(form.focus, last);
        assert!(rect(&form, Control::Recent(0)).is_none());
        assert_eq!(rect(&form, Control::Save), Some(save));
        let target = rect(&form, last).unwrap();
        assert_eq!(
            form.click(target.x + 1., target.y + 1., 800., 600., 1.),
            WorkspaceFormAction::Reopen(projects[7].clone()),
        );
        form.set_recent(projects[..2].to_vec());
        assert_eq!(form.focus, Control::Folder);
        assert!(rect(&form, Control::Recent(0)).is_some());
    }

    #[test]
    fn open_folders_are_hidden_from_the_recent_list() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        form.set_recent(two_projects());
        // A project reopened while the list was stale disappears at once.
        form.hide_open(vec![PathBuf::from("/home/tim/daedalus")]);
        assert_eq!(form.recent.len(), 1);
        assert_eq!(form.recent[0].name, "notes");
        // A refresh that still lists it (the daemon filters on its own timing) stays hidden,
        // also after the form is opened again.
        form.set_recent(two_projects());
        assert_eq!(form.recent.len(), 1);
        form.begin(Path::new("/home/dev"));
        form.set_recent(two_projects());
        assert_eq!(form.recent.len(), 1);
        // Closing the workspace makes it eligible again.
        form.hide_open(Vec::new());
        form.set_recent(two_projects());
        assert_eq!(form.recent.len(), 2);
    }

    #[test]
    fn enter_on_recent_row_reopens() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        form.set_recent(two_projects());
        let mods = ModifiersState::empty();
        form.set_focus(Control::Recent(1));
        assert_eq!(
            form.key(&Key::Named(NamedKey::Enter), mods),
            WorkspaceFormAction::Reopen(two_projects()[1].clone())
        );
        assert_eq!(
            form.key(&Key::Named(NamedKey::Space), mods),
            WorkspaceFormAction::Reopen(two_projects()[1].clone())
        );
        let (_, row) = form
            .controls(form.modal_rect(800.0, 600.0, 1.0))
            .into_iter()
            .find(|(control, _)| *control == Control::Recent(0))
            .unwrap();
        assert_eq!(
            form.click(row.x + 1.0, row.y + 1.0, 800.0, 600.0, 1.0),
            WorkspaceFormAction::Reopen(two_projects()[0].clone())
        );
        assert_eq!(form.focus, Control::Recent(0));
        form.start_submission();
        assert!(!form.enabled(Control::Recent(0)));
        assert_eq!(form.activate(Control::Recent(0)), WorkspaceFormAction::None);
        // Reopening keeps the list when the form is opened again later.
        form.open = false;
        form.begin(Path::new("/home/dev"));
        assert_eq!(form.recent().len(), 2);
    }

    #[test]
    fn recent_refresh_keeps_focused_project_and_falls_back_if_removed() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        let projects = two_projects();
        form.set_recent(projects.clone());
        form.set_focus(Control::Recent(0));
        form.set_recent(vec![projects[1].clone(), projects[0].clone()]);
        assert_eq!(
            form.key(&Key::Named(NamedKey::Enter), ModifiersState::empty()),
            WorkspaceFormAction::Reopen(projects[0].clone())
        );
        form.hide_open(vec![projects[0].root_dir.clone()]);
        assert_eq!(form.focus, Control::Folder);
    }

    #[test]
    fn empty_recent_list_keeps_todays_form() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("/home/dev"));
        form.set_recent(Vec::new());
        let modal = form.modal_rect(800.0, 600.0, 1.0);
        assert_eq!(modal, Rect::new(140.0, 182.0, 520.0, 236.0));
        let controls = form.controls(modal);
        assert_eq!(controls.len(), 5);
        let (control, folder) = controls[0];
        assert_eq!(control, Control::Folder);
        for (got, want) in [
            (folder.x, 160.8),
            (folder.y, 235.8),
            (folder.width, 478.4),
            (folder.height, crate::layout::FIELD_HEIGHT),
        ] {
            assert!((got - want).abs() < 0.01, "{got} != {want}");
        }
        assert_eq!(form.heading(), "New workspace");
        form.set_recent(two_projects());
        assert_eq!(form.heading(), "New workspace");
        let taller = form.modal_rect(800.0, 600.0, 1.0);
        assert!(taller.height > modal.height);
        // Adding recent projects keeps the fields the same height.
        let name = form.controls(taller)[1].1;
        assert!((name.height - crate::layout::FIELD_HEIGHT).abs() < 0.01);
        // A small window shrinks the dialog instead of pushing it off screen.
        let small = form.modal_rect(320.0, 240.0, 1.0);
        assert!(small.y >= 0.0 && small.bottom() <= 240.0);
        assert!(
            form.controls(small)
                .iter()
                .all(|(_, r)| r.bottom() <= small.bottom() + 0.01)
        );
    }

    #[test]
    fn equally_recent_projects_with_the_same_name_keep_distinct_folders() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new(""));
        form.set_recent(
            ["team-a", "team-b"]
                .map(|team| RecentProject {
                    name: "API".into(),
                    root_dir: PathBuf::from(format!(
                        "/srv/{team}/projects/daedalus-suite/services/api"
                    )),
                    last_used: 1_000,
                    has_setup: true,
                })
                .into(),
        );
        let labels = [
            form.recent_label(0, 29, 1_000),
            form.recent_label(1, 29, 1_000),
        ];
        assert!(labels[0].starts_with("API   team-a"));
        assert!(labels[1].starts_with("API   team-b"));
        assert!(labels.iter().all(|label| label.ends_with("   just now")));
    }

    #[test]
    fn recent_rows_name_project_folder_and_when_it_was_used() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new(""));
        form.set_recent(two_projects());
        assert_eq!(
            form.recent_label(0, 60, 1_000 + 2 * 3600 + 5),
            "daedalus   /home/tim/daedalus   2 hours ago"
        );
        let narrow = form.recent_label(0, 30, 1_000);
        assert!(narrow.starts_with("daedalus   …") && narrow.ends_with("   just now"));
        assert!(narrow.chars().count() <= 30);
        for (age, text) in [
            (59, "just now"),
            (60, "1 minute ago"),
            (125, "2 minutes ago"),
            (3_600, "1 hour ago"),
            (86_400, "yesterday"),
            (3 * 86_400, "3 days ago"),
        ] {
            assert_eq!(relative_time(10_000_000 - age, 10_000_000), text);
        }
        assert_eq!(relative_time(20, 10), "just now");
        assert_eq!(form.hint(), "Tab to move · Esc to cancel");
        form.set_focus(Control::Recent(0));
        assert_eq!(
            form.hint(),
            "Enter opens this project · Tab to move · Esc to cancel"
        );
        assert!(
            form.visible_label(Control::Recent(0), 80)
                .starts_with("daedalus   /home/tim/daedalus   ")
        );
    }

    #[test]
    fn mouse_uses_same_focus_and_actions_as_keyboard() {
        let mut form = WorkspaceForm::default();
        form.begin(Path::new("."));
        for (control, rect) in form.controls(form.modal_rect(800.0, 600.0, 1.0)) {
            let action = form.click(rect.x + 1.0, rect.y + 1.0, 800.0, 600.0, 1.0);
            match control {
                Control::Name => form.insert_text("Demo"),
                Control::Folder => {
                    assert_eq!(form.focus, Control::Folder)
                }
                Control::Save => assert!(matches!(action, WorkspaceFormAction::Save { .. })),
                Control::CreateOnly => {
                    assert!(matches!(action, WorkspaceFormAction::CreateOnly { .. }))
                }
                Control::Cancel => assert_eq!(action, WorkspaceFormAction::Cancel),
                Control::Recent(_) | Control::RetryRecent => {
                    unreachable!("no recent controls in this form")
                }
            }
        }
    }
}
