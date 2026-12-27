use super::*;

const REVIEW_BYTES: usize = 16 * 1024;

impl DaedalusApp {
    pub(super) fn machine_commit(
        &mut self,
        choice: FileChoice,
        workspace: WorkspaceId,
        pane: PaneId,
    ) {
        self.expire_machine_review(Instant::now());
        if !self.machines.commit_target_current(&self.config) {
            self.reject_review("Machine or credentials changed. Reconnect and refresh Changes.");
            return;
        }
        let Some(read) = self.files.as_mut() else {
            return;
        };
        let Some((session, machine)) = read.machine.clone() else {
            return;
        };
        if read.machine != self.state.daemon_features.machine_commit
            || read.session != self.state.action_palette.session()
            || read.cwd != self.state.panes[&pane].summary.cwd
            || read.ticket.is_some()
        {
            return;
        }
        let (ticket, command) = if choice == FileChoice::ReviewMachineCommit {
            let Some(changes) = &read.reviewed else {
                return;
            };
            if !self.state.action_palette.is_commit_message() || read.approval.is_some() {
                return;
            }
            let message = match self.state.action_palette.commit_message() {
                Ok(message) => message.to_owned(),
                Err(error) => {
                    self.file_rows(vec![row(error, choice), row("Cancel", FileChoice::Changes)]);
                    return;
                }
            };
            let ticket = Uuid::new_v4();
            read.approval = Some(Approval {
                ticket,
                expires: Instant::now() + Duration::from_secs(60),
                message: message.clone(),
                host: self.state.remote_host.clone(),
                git: self.state.active_workspace().and_then(|ws| ws.git_status),
            });
            (
                ticket,
                UiCommand::ReviewMachineCommit {
                    ticket,
                    session,
                    machine,
                    workspace,
                    pane,
                    revision: changes.revision.clone(),
                    message,
                },
            )
        } else {
            let Some(approval) = read.approval.take() else {
                return;
            };
            let ticket = approval.ticket;
            read.reviewed = None;
            (ticket, UiCommand::ConfirmMachineCommit { ticket })
        };
        read.ticket = Some(ticket);
        read.choice = choice;
        self.state.action_palette.query.clear();
        self.file_rows(vec![notice("Waiting for machine…")]);
        if !self.send_command(command) {
            self.receive_files(ticket, Err("Connection lost.".into()));
        }
    }

    pub(super) fn show_machine_review(&mut self, result: Result<FileReply, String>) {
        if self.expire_machine_review(Instant::now()).is_none() {
            return;
        }
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => return self.reject_review(&error),
        };
        let Some(text) = self
            .files
            .as_ref()
            .and_then(|read| review_text(read, reply))
        else {
            return self
                .reject_review("Review incomplete, changed or too large. Use Git on the host.");
        };
        let (width, height, scale) = self.viewport_metrics().map_or((680., 600., 1.), |v| {
            (v.size.width as f32, v.size.height as f32, v.scale_factor)
        });
        if width < 280. * scale || height < 180. * scale {
            return self.reject_review("Enlarge the window and review again.");
        }
        let layout = daedalus_ui::layout::picker::action_palette_choices_layout(
            width,
            height,
            scale,
            &self.state,
        );
        let mut rows = vec![row("Cancel", FileChoice::Changes)];
        rows.extend(file_preview_rows(&text, &layout).into_iter().map(notice));
        rows.push(row(
            "Confirm machine commit",
            FileChoice::ConfirmMachineCommit,
        ));
        self.file_rows(rows);
    }
}

// Use quoted ASCII with explicit escapes for controls, bidi text, literal
// backslashes and line endings. A patch line cannot impersonate a heading.
fn review_text(read: &Read, reply: FileReply) -> Option<String> {
    use std::fmt::Write;
    let FileReply::MachineReview {
        checkout,
        changes,
        patches,
    } = reply
    else {
        return None;
    };
    let approval = read.approval.as_ref()?;
    let (_, machine) = read.machine.as_ref()?;
    if checkout.as_os_str().is_empty()
        || changes.revision.is_empty()
        || changes.branch.as_deref()?.is_empty()
        || patches.is_empty()
        || &changes != read.reviewed.as_ref()?
        || changes.entries.is_empty()
        || changes.entries.len() > 128
    {
        return None;
    }
    let mut text = String::new();
    for (label, value) in [
        ("Host", approval.host.as_deref().unwrap_or("SSH")),
        ("Machine ID", machine.as_str()),
        ("Checkout", checkout.to_str()?),
        ("Branch", changes.branch.as_deref()?),
        ("Revision", changes.revision.as_str()),
        ("Message", approval.message.as_str()),
    ] {
        writeln!(text, "{label} · \"{}\"", value.escape_default()).ok()?;
    }
    let mut patches = patches.into_iter();
    for entry in &changes.entries {
        if entry.conflicted
            || entry.path.is_empty()
            || (entry.index == " " && entry.worktree == " ")
        {
            return None;
        }
        for (section, needed) in [
            (
                DiffSection::Staged,
                !matches!(entry.index.as_str(), " " | "?"),
            ),
            (
                DiffSection::Unstaged,
                !matches!(entry.worktree.as_str(), " " | "?"),
            ),
            (DiffSection::Untracked, entry.index == "?"),
        ] {
            if !needed {
                continue;
            }
            let (path, actual, patch) = patches.next()?;
            let source = patch.text?;
            if path != entry.path
                || section != actual
                || patch.truncated
                || source.len() as u64 != patch.size
                || source.len() > REVIEW_BYTES
                || (source.is_empty() && section != DiffSection::Untracked)
            {
                return None;
            }
            write!(text, "{section:?} · ").ok()?;
            if let Some(old) = &entry.old_path {
                write!(text, "\"{}\" → ", old.escape_default()).ok()?;
            }
            writeln!(text, "\"{}\" · {} bytes", path.escape_default(), patch.size).ok()?;
            for line in source.split_inclusive('\n') {
                writeln!(text, "  \"{}\"", line.escape_default()).ok()?;
                if text.len() > REVIEW_BYTES {
                    return None;
                }
            }
        }
    }
    if patches.next().is_some() || text.len() > REVIEW_BYTES || text.lines().count() > 500 {
        return None;
    }
    Some(text)
}
