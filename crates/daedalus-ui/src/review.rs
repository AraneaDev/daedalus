//! Viewer-local review drawer. All paths use the daemon's workspace-relative syntax.
mod machine;
use super::DaedalusApp;
use daedalus_proto::actions_v2::{
    ActionRequest, ChangeSet, DiffSection, FileKind, FilePage, FilePreview, LineCounts,
};
use daedalus_proto::{PaneId, WorkspaceId};
use daedalus_ui::bridge::{FileReply, UiCommand};
use daedalus_ui::renderer::text::file_preview_rows;
use daedalus_ui::state::{FileChoice, SessionAction};
use std::time::{Duration, Instant};
use uuid::Uuid;

struct Approval {
    ticket: Uuid,
    expires: Instant,
    message: String,
    host: Option<String>,
    git: Option<daedalus_proto::GitWorkspaceStatus>,
}

const PAGE: usize = 200;
pub(super) const UNKNOWN_COMMIT: &str = "Commit outcome unknown. Refresh Changes on the original machine. Check Git status and locks before retrying.";

pub(super) struct Read {
    ticket: Option<Uuid>,
    cwd: Option<std::path::PathBuf>,
    page: usize,
    session: u64,
    choice: FileChoice,
    preview: Option<FilePreview>,
    reviewed: Option<ChangeSet>,
    machine: Option<(Uuid, String)>,
    approval: Option<Approval>,
}

fn row(label: impl Into<String>, choice: FileChoice) -> SessionAction {
    SessionAction::Files {
        label: label.into(),
        choice,
    }
}

fn notice(label: impl Into<String>) -> SessionAction {
    row(label, FileChoice::Notice)
}

fn follow() -> SessionAction {
    row("Follow focused pane", FileChoice::List(None, 0))
}

fn parent(relative: &str) -> String {
    relative.rsplit_once('/').map_or("", |(dir, _)| dir).into()
}

fn directory(page: FilePage, offset: usize) -> Vec<SessionAction> {
    let dir = page.relative;
    let mut rows = vec![
        notice(if page.fallback {
            "Showing workspace root · Pane directory outside workspace or unavailable".to_owned()
        } else {
            format!("./{}", dir.escape_debug())
        }),
        follow(),
    ];
    if !dir.is_empty() {
        rows.push(row(
            "Parent folder",
            FileChoice::List(Some(parent(&dir)), 0),
        ));
    }
    let at = |offset| FileChoice::List(Some(dir.clone()), offset);
    if offset > 0 {
        rows.push(row("Previous page", at(offset.saturating_sub(PAGE))));
    }
    if page.entries.is_empty() {
        rows.push(notice("No entries in this folder."));
    }
    for entry in page.entries {
        let path = if dir.is_empty() {
            entry.name.clone()
        } else {
            format!("{dir}/{}", entry.name)
        };
        let name = entry.name.escape_debug();
        rows.push(match entry.kind {
            FileKind::Directory => row(format!("{name}/"), FileChoice::List(Some(path), 0)),
            FileKind::File => row(
                format!("{name} · {} bytes", entry.size),
                FileChoice::Preview(path, offset),
            ),
            FileKind::Symlink => notice(format!("{name} · Symbolic link · Unavailable")),
            FileKind::Other => notice(format!("{name} · Special file · Unavailable")),
        });
    }
    if let Some(next) = page.next_offset {
        rows.push(row("Next page", at(next)));
    }
    rows
}

fn changes(set: &ChangeSet) -> Vec<SessionAction> {
    let branch = set
        .branch
        .as_deref()
        .or_else(|| {
            set.head
                .as_deref()
                .map(|head| &head[..head.floor_char_boundary(10)])
        })
        .unwrap_or("Unborn branch");
    let mut rows = vec![
        notice(format!(
            "{} · ./{} · {} changed",
            branch.escape_debug(),
            set.relative.escape_debug(),
            set.entries.len()
        )),
        row("Refresh Changes", FileChoice::Changes),
        row("Files", FileChoice::List(None, 0)),
    ];
    if set.entries.is_empty() {
        rows.push(notice("Working tree clean."));
    }
    for entry in &set.entries {
        let path = entry.path.escape_debug().to_string();
        let label = entry.old_path.as_ref().map_or_else(
            || path.clone(),
            |old| format!("{} → {path}", old.escape_debug()),
        );
        if entry.conflicted {
            rows.push(notice(format!("Unresolved conflict · {label}")));
            continue;
        }
        let mut add = |section, status: &str, counts: Option<LineCounts>| {
            let stats =
                counts.map_or_else(String::new, |c| format!(" +{} -{}", c.added, c.deleted));
            rows.push(row(
                format!("{section:?} · {status}{stats} · {label}"),
                FileChoice::Diff {
                    revision: set.revision.clone(),
                    path: entry.path.clone(),
                    section,
                },
            ));
        };
        if entry.index == "?" {
            add(DiffSection::Untracked, "?", None);
        } else {
            if entry.index != " " {
                add(DiffSection::Staged, &entry.index, entry.staged);
            }
            if entry.worktree != " " {
                add(DiffSection::Unstaged, &entry.worktree, entry.unstaged);
            }
        }
    }
    rows
}

// Page boundaries belong to the source, so changing the font or resizing
// cannot move bytes to an earlier or later page. Bound single-line files too.
fn text_pages(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let limit = text.floor_char_boundary(8192.min(text.len()));
        let end = text[..limit]
            .match_indices('\n')
            .nth(PAGE - 1)
            .map_or(limit, |(at, _)| at + 1);
        let (page, rest) = text.split_at(end);
        text = rest;
        Some(page)
    })
}

impl DaedalusApp {
    pub(super) fn open_review(&mut self, choice: FileChoice) {
        if choice == FileChoice::Changes && !self.state.daemon_features.changes {
            return;
        }
        let Some(pane) = self.state.files_pane() else {
            return;
        };
        self.open_session_choices(vec![follow()]);
        self.state.action_palette.context.1 = Some(pane);
        self.read_files(choice);
    }

    fn file_target(&self) -> Option<(WorkspaceId, PaneId)> {
        let palette = &self.state.action_palette;
        let target = (self.state.active_workspace_id?, self.state.files_pane()?);
        (palette.open && palette.is_files() && palette.context == (Some(target.0), Some(target.1)))
            .then_some(target)
    }

    fn discard_file_read(&mut self) {
        let Some(read) = self.files.take() else {
            return;
        };
        if let Some(approval) = read.approval {
            self.send_command(UiCommand::CancelMachineCommit {
                ticket: approval.ticket,
            });
        } else if read.choice == FileChoice::ConfirmMachineCommit && read.ticket.is_some() {
            // Git may already have updated the branch. Dropping the ticket
            // prevents a late reply from reaching a different panel.
            self.show_toast(UNKNOWN_COMMIT, true);
        }
    }

    fn reject_review(&mut self, reason: &str) {
        self.discard_file_read();
        self.file_rows(vec![
            notice(reason),
            row("Refresh Changes", FileChoice::Changes),
        ]);
    }

    pub(super) fn expire_machine_review(&mut self, now: Instant) -> Option<Instant> {
        self.files.as_ref()?.machine.as_ref()?;
        self.close_stale_files();
        let expires = self.files.as_ref()?.approval.as_ref()?.expires;
        if now >= expires {
            self.reject_review("Review expired. Refresh Changes.");
            None
        } else {
            Some(expires)
        }
    }

    pub(super) fn close_stale_files(&mut self) {
        if let Some(read) = &self.files
            && read.machine.is_some()
            && (read.machine != self.state.daemon_features.machine_commit
                || read.session != self.state.action_palette.session()
                || read.approval.as_ref().is_some_and(|approval| {
                    approval.host != self.state.remote_host
                        || approval.git
                            != self.state.active_workspace().and_then(|ws| ws.git_status)
                }))
        {
            if self.state.action_palette.is_files()
                && read.session == self.state.action_palette.session()
            {
                self.state.action_palette.close();
            }
            self.discard_file_read();
            return;
        }
        if !self.state.action_palette.is_files() {
            self.discard_file_read();
        } else if let Some((_, pane)) = self.file_target() {
            if let Some(read) = &self.files
                && read.cwd != self.state.panes[&pane].summary.cwd
            {
                let choice = if matches!(read.choice, FileChoice::Changes | FileChoice::Diff { .. })
                {
                    FileChoice::Changes
                } else {
                    FileChoice::List(None, 0)
                };
                self.read_files(choice);
            }
        } else {
            self.state.action_palette.close();
            self.discard_file_read();
        }
    }

    pub(super) fn read_files(&mut self, choice: FileChoice) {
        let Some((workspace_id, pane_id)) = self.file_target() else {
            return;
        };
        if matches!(
            choice,
            FileChoice::ReviewMachineCommit | FileChoice::ConfirmMachineCommit
        ) {
            self.machine_commit(choice, workspace_id, pane_id);
            return;
        }
        let request = match &choice {
            FileChoice::Notice
            | FileChoice::ReviewMachineCommit
            | FileChoice::ConfirmMachineCommit => return,
            FileChoice::CommitMessage | FileChoice::ReviewCommit | FileChoice::ConfirmCommit => {
                let Some(read) = &self.files else { return };
                let Some(set) = &read.reviewed else { return };
                let remote = read.machine.is_some()
                    && read.machine == self.state.daemon_features.machine_commit;
                if !(self.state.daemon_features.commit_all
                    || (remote && choice == FileChoice::CommitMessage))
                    || read.cwd != self.state.panes[&pane_id].summary.cwd
                    || read.session != self.state.action_palette.session()
                {
                    return;
                }
                if choice == FileChoice::CommitMessage {
                    self.state.action_palette.set_query(String::new());
                    self.file_rows(vec![
                        if remote {
                            row("Review machine commit", FileChoice::ReviewMachineCommit)
                        } else {
                            row("Review included files", FileChoice::ReviewCommit)
                        },
                        row("Cancel", FileChoice::Changes),
                    ]);
                    return;
                }
                let message = match self.state.action_palette.commit_message() {
                    Ok(message) => message.to_owned(),
                    Err(error) => {
                        self.file_rows(vec![
                            row(error, FileChoice::ReviewCommit),
                            row("Cancel", FileChoice::Changes),
                        ]);
                        return;
                    }
                };
                if choice == FileChoice::ReviewCommit {
                    let mut rows = vec![
                        row("Cancel", FileChoice::Changes),
                        notice(
                            "Commit all working changes, including untracked files and deletions",
                        ),
                    ];
                    let (width, height, scale) =
                        self.viewport_metrics().map_or((680., 600., 1.), |v| {
                            (v.size.width as f32, v.size.height as f32, v.scale_factor)
                        });
                    let layout = daedalus_ui::layout::picker::action_palette_choices_layout(
                        width,
                        height,
                        scale,
                        &self.state,
                    );
                    let mut add = |line: String| {
                        rows.extend(file_preview_rows(&line, &layout).into_iter().map(notice))
                    };
                    add(format!(
                        "{} · ./{}",
                        set.branch.as_deref().unwrap_or_default().escape_debug(),
                        set.relative.escape_debug()
                    ));
                    add(format!("Message · {}", message.escape_debug()));
                    for entry in &set.entries {
                        let old = entry
                            .old_path
                            .as_deref()
                            .map_or_else(String::new, |name| format!("{} → ", name.escape_debug()));
                        add(format!(
                            "{}{} · {old}{}",
                            entry.index,
                            entry.worktree,
                            entry.path.escape_debug()
                        ));
                    }
                    rows.push(row("Confirm commit all", FileChoice::ConfirmCommit));
                    self.file_rows(rows);
                    return;
                }
                ActionRequest::CommitAll {
                    workspace_id,
                    pane_id,
                    revision: set.revision.clone(),
                    message,
                    confirmed: true,
                }
            }

            FileChoice::Changes => ActionRequest::ListChanges {
                workspace_id,
                pane_id,
            },
            FileChoice::Diff {
                revision,
                path,
                section,
            } => ActionRequest::PreviewDiff {
                workspace_id,
                pane_id,
                revision: revision.clone(),
                path: path.clone(),
                section: *section,
            },
            FileChoice::Text(start) => {
                self.render_preview(*start);
                return;
            }
            FileChoice::List(relative, offset) => ActionRequest::ListFiles {
                workspace_id,
                pane_id,
                relative: relative.clone(),
                offset: *offset,
            },
            FileChoice::Preview(relative, _) => ActionRequest::PreviewFile {
                workspace_id,
                pane_id,
                relative: relative.clone(),
            },
        };
        self.discard_file_read();
        self.state.action_palette.query.clear();
        let ticket = Uuid::new_v4();
        self.files = Some(Read {
            ticket: Some(ticket),
            cwd: self.state.panes[&pane_id].summary.cwd.clone(),
            page: 0,
            session: self.state.action_palette.session(),
            choice,
            preview: None,
            reviewed: None,
            machine: self.state.daemon_features.machine_commit.clone(),
            approval: None,
        });
        self.file_rows(vec![notice("Loading…")]);
        if !self.send_command(UiCommand::ReadFiles {
            ticket,
            request: Box::new(request),
        }) {
            self.receive_files(ticket, Err("Reconnect to browse files.".into()));
        }
    }

    pub(super) fn receive_files(&mut self, ticket: Uuid, result: Result<FileReply, String>) {
        let Some((_, pane)) = self.file_target() else {
            return;
        };
        let Some(read) = self.files.as_mut() else {
            return;
        };
        if read.ticket != Some(ticket)
            || read.cwd != self.state.panes[&pane].summary.cwd
            || read.session != self.state.action_palette.session()
        {
            return;
        }
        read.ticket = None;
        let rows = match (&read.choice, result) {
            (FileChoice::List(_, offset), Ok(FileReply::Page(page))) => {
                let mut rows = directory(page, *offset);
                if self.state.daemon_features.changes {
                    rows.insert(1, row("Changes", FileChoice::Changes));
                }
                rows
            }
            (FileChoice::Changes, Ok(FileReply::Changes(set))) => {
                let mut rows = changes(&set);
                if (self.state.daemon_features.commit_all || read.machine.is_some())
                    && set.branch.is_some()
                    && !set.entries.is_empty()
                    && !set.entries.iter().any(|e| e.conflicted)
                {
                    rows.insert(2, row("Commit all…", FileChoice::CommitMessage));
                    read.reviewed = Some(set);
                } else if self.state.remote_host.is_some()
                    && read.machine.is_none()
                    && !self.state.daemon_features.commit_all
                {
                    rows.push(notice(
                        "Machine commits unavailable. Check daemon version and owner permissions.",
                    ));
                }
                rows
            }
            (FileChoice::ReviewMachineCommit, result) => {
                self.show_machine_review(result);
                return;
            }
            (FileChoice::ConfirmMachineCommit, Err(error)) => vec![
                notice(error),
                notice("Check Git status and locks before retrying."),
                row("Refresh Changes", FileChoice::Changes),
            ],
            (
                FileChoice::ConfirmCommit | FileChoice::ConfirmMachineCommit,
                Ok(FileReply::Committed(id)),
            ) => vec![
                notice(format!("Committed {id}")),
                row("Refresh Changes", FileChoice::Changes),
            ],
            (FileChoice::ConfirmCommit, Err(error)) => vec![
                notice(error),
                notice("Check Git status before trying again."),
                row("Refresh Changes", FileChoice::Changes),
            ],
            (
                FileChoice::Preview(..) | FileChoice::Diff { .. },
                Ok(FileReply::Preview(preview)),
            ) => {
                read.preview = Some(preview);
                self.render_preview(0);
                return;
            }
            (_, result) => {
                let mut rows = vec![
                    notice(
                        result
                            .err()
                            .unwrap_or_else(|| "Unexpected file response.".into()),
                    ),
                    follow(),
                ];
                if self.state.daemon_features.changes {
                    rows.push(row("Refresh Changes", FileChoice::Changes));
                }
                if let FileChoice::Preview(path, offset) = &read.choice {
                    rows.push(row(
                        "Back to folder",
                        FileChoice::List(Some(parent(path)), *offset),
                    ));
                }
                rows
            }
        };
        self.file_rows(rows);
    }

    pub(super) fn reflow_file_preview(&mut self) {
        if self.file_target().is_some()
            && self
                .files
                .as_ref()
                .is_some_and(|r| r.approval.is_some() && r.ticket.is_none())
        {
            self.reject_review("Window changed. Refresh Changes to review again.");
            return;
        }
        if self.file_target().is_some()
            && let Some(read) = &self.files
            && read.preview.is_some()
        {
            let selected = self.state.action_palette.selected_index;
            self.render_preview(read.page);
            self.state.action_palette.selected_index =
                selected.min(self.state.palette_len().saturating_sub(1));
        }
    }

    fn render_preview(&mut self, start: usize) {
        let metrics = self.viewport_metrics();

        let Some(Read {
            choice,
            preview: Some(preview),
            page,
            ..
        }) = &mut self.files
        else {
            return;
        };
        *page = start;
        let (back, title) = match choice {
            FileChoice::Preview(path, offset) => (
                row(
                    "Back to folder",
                    FileChoice::List(Some(parent(path)), *offset),
                ),
                format!("{} · {} bytes", path.escape_debug(), preview.size),
            ),
            FileChoice::Diff { path, section, .. } => (
                row("Back to Changes", FileChoice::Changes),
                format!("{section:?} · {}", path.escape_debug()),
            ),
            _ => return,
        };
        let mut rows = vec![back.clone(), notice(title)];
        if preview.truncated {
            rows.push(notice("Preview truncated at 256 KiB."));
        }
        if start > 0 {
            rows.push(row("Previous page", FileChoice::Text(start - 1)));
        }
        match preview.text.as_deref() {
            None => rows.push(notice("Binary file · No text preview.")),
            Some("") if matches!(choice, FileChoice::Diff { .. }) => {
                rows.push(notice("No text changes."))
            }
            Some("") => rows.push(notice("Empty file.")),
            Some(text) => {
                let (width, height, scale) = metrics.map_or((680., 600., 1.), |v| {
                    (v.size.width as f32, v.size.height as f32, v.scale_factor)
                });
                let layout = daedalus_ui::layout::picker::action_palette_choices_layout(
                    width,
                    height,
                    scale,
                    &self.state,
                );
                let mut pages = text_pages(text);
                if let Some(page) = pages.nth(start) {
                    rows.extend(file_preview_rows(page, &layout).into_iter().map(notice));
                }
                if pages.next().is_some() {
                    rows.push(row("Next page", FileChoice::Text(start + 1)));
                }
                rows.push(back);
            }
        }
        self.file_rows(rows);
    }

    fn file_rows(&mut self, rows: Vec<SessionAction>) {
        self.state.action_palette.selected_index = 0;
        self.state.action_palette.session_actions = Some(rows);
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_ui::layout::picker::choice_picker_layout;

    #[test]
    fn phase_01_wide_source_reflows_without_changing_pages() {
        let text = "WW界".repeat(2200);
        let pages: Vec<_> = text_pages(&text).collect();
        assert_eq!(pages.len(), 2);
        let wrap = |page, width| {
            file_preview_rows(page, &choice_picker_layout(width, 600., 1., 5, 0, false))
        };
        let narrow = wrap(pages[0], 240.);
        let wide = wrap(pages[0], 600.);
        assert!(narrow.len() > wide.len());
        assert_eq!(narrow.concat(), wide.concat());
        assert_eq!(narrow.concat() + &wrap(pages[1], 600.).concat(), text);
    }
}
