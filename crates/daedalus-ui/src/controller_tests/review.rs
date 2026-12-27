use super::*;
use daedalus_proto::actions_v2::{ActionRequest, FileEntry, FileKind, FilePage, FilePreview};
use daedalus_ui::{bridge::FileReply, state::GlobalCommand};

fn reply(w: &mut Workbench, ticket: uuid::Uuid, result: FileReply) {
    w.app.handle_daemon_event(UiEvent::FilesRead {
        ticket,
        result: Ok(result),
    });
}

fn request(w: &Workbench) -> (uuid::Uuid, ActionRequest) {
    let UiCommand::ReadFiles { ticket, request } = w.command() else {
        panic!("expected Files request")
    };
    (ticket, *request)
}

fn labels(w: &Workbench) -> Vec<String> {
    w.app
        .state
        .action_palette
        .session_actions
        .as_ref()
        .unwrap()
        .iter()
        .map(|row| row.label())
        .collect()
}

fn choose(w: &mut Workbench, prefix: &str) {
    w.app.state.action_palette.selected_index = labels(w)
        .iter()
        .position(|label| label.starts_with(prefix))
        .expect("missing Files choice");
    w.app.confirm_workspace_action();
}

fn page(dir: &str, name: &str, kind: FileKind) -> FilePage {
    FilePage {
        relative: dir.into(),
        fallback: false,
        next_offset: None,
        entries: vec![FileEntry {
            name: name.into(),
            kind,
            size: 7,
        }],
    }
}

#[test]
fn phase_01_preview_focus_change() {
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Files")]);
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    let preview = |w: &mut Workbench, name: &str| {
        w.app.handle_ui_action(UiAction::OpenFiles);
        let (ticket, ActionRequest::ListFiles { pane_id, .. }) = request(w) else {
            panic!()
        };
        reply(w, ticket, FileReply::Page(page("", name, FileKind::File)));
        choose(w, name);
        let (
            ticket,
            ActionRequest::PreviewFile {
                pane_id: target, ..
            },
        ) = request(w)
        else {
            panic!()
        };
        assert_eq!(pane_id, target);
        ticket
    };
    let a = preview(&mut w, "a.txt");
    w.app.state.focus_role_shortcut(PaneRole::Service);
    assert!(!w.app.state.action_palette.open);
    let b = preview(&mut w, "b.txt");
    for (ticket, text) in [(b, "current"), (a, "stale")] {
        reply(
            &mut w,
            ticket,
            FileReply::Preview(FilePreview {
                text: Some(text.into()),
                size: 7,
                truncated: false,
            }),
        );
    }
    assert!(labels(&w).contains(&"current".to_string()));
    assert!(!labels(&w).contains(&"stale".to_string()));
}

#[test]
fn phase_01_files_navigation() {
    let mut w = Workbench::new();
    let ws = workspace("Review");
    let id = ws.id;
    w.app
        .state
        .set_workspaces(vec![ws, workspace("Other checkout")]);
    let mut document = daedalus_proto::workbench::WorkspaceDocument::new("Review".into());
    document.layout.upper_preset = Some("first".into());
    document.layout.lower_preset = Some("second".into());
    w.app.state.workbench = Some((
        id,
        daedalus_proto::workbench::WorkbenchState {
            revision: 1,
            repo_baseline: None,
            document: document.clone(),
        },
    ));
    assert!(
        !w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Files)
    );
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    assert!(
        w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Files)
    );
    w.app.handle_ui_action(UiAction::ToggleCommandPalette);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("files".into()));
    w.app.handle_ui_action(UiAction::ActionPaletteConfirm);
    let (
        ticket,
        ActionRequest::ListFiles {
            workspace_id,
            relative: None,
            offset: 0,
            ..
        },
    ) = request(&w)
    else {
        panic!()
    };
    assert_eq!(workspace_id, id);
    let mut root = page("", "folder", FileKind::Directory);
    root.fallback = true;
    reply(&mut w, ticket, FileReply::Page(root));
    assert!(labels(&w)[0].contains("workspace root"));
    let layout =
        daedalus_ui::layout::picker::action_palette_choices_layout(1000., 600., 1., &w.app.state);
    assert_eq!(layout.modal.right(), 1000.);
    let folder = layout
        .choice_rect(
            labels(&w)
                .iter()
                .position(|label| label == "folder/")
                .unwrap(),
        )
        .unwrap();
    w.app.handle_cursor_moved(folder.x + 5., folder.y + 5.);
    w.app.click_at(ViewportMetrics {
        size: (1000, 600).into(),
        scale_factor: 1.,
        cell: (8., 16.),
    });
    let (
        ticket,
        ActionRequest::ListFiles {
            relative: Some(dir),
            offset: 0,
            ..
        },
    ) = request(&w)
    else {
        panic!()
    };
    assert_eq!(dir, "folder");
    let mut first = page(&dir, "foo", FileKind::File);
    first.next_offset = Some(200);
    reply(&mut w, ticket, FileReply::Page(first));
    choose(&mut w, "Next page");
    let (ticket, ActionRequest::ListFiles { offset: 200, .. }) = request(&w) else {
        panic!()
    };
    reply(
        &mut w,
        ticket,
        FileReply::Page(page(&dir, "two words", FileKind::File)),
    );
    choose(&mut w, "two words");
    let (ticket, ActionRequest::PreviewFile { relative, .. }) = request(&w) else {
        panic!()
    };
    assert_eq!(relative, "folder/two words");
    reply(
        &mut w,
        ticket,
        FileReply::Preview(FilePreview {
            text: None,
            truncated: false,
            size: 7,
        }),
    );
    assert!(labels(&w).iter().any(|label| label.contains("Binary file")));
    choose(&mut w, "Back to folder");
    let (
        ticket,
        ActionRequest::ListFiles {
            relative: Some(back),
            offset: 200,
            ..
        },
    ) = request(&w)
    else {
        panic!()
    };
    assert_eq!(back, dir);
    let other = w.app.state.workspaces[1].id;
    w.app.state.select_workspace(other);
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("", "old", FileKind::File)),
    );
    assert!(!w.app.state.action_palette.open);
    w.app.state.select_workspace(id);
    assert_eq!(w.app.state.workbench.as_ref().unwrap().1.document, document);
}

#[test]
fn phase_01_text_pages_stay_local_and_report_truncation() {
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Files")]);
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    w.app.handle_ui_action(UiAction::OpenFiles);
    let (ticket, _) = request(&w);
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("src", "long.txt", FileKind::File)),
    );
    choose(&mut w, "long.txt");
    let (ticket, _) = request(&w);
    let text = format!("{}last", "    body\n".repeat(200));
    reply(
        &mut w,
        ticket,
        FileReply::Preview(FilePreview {
            text: Some(text),
            truncated: true,
            size: 300_000,
        }),
    );
    assert!(labels(&w).iter().any(|label| label.contains("truncated")));
    assert!(!labels(&w).iter().any(|label| label == "last"));
    choose(&mut w, "Next page");
    assert!(labels(&w).iter().any(|label| label == "last"));
    choose(&mut w, "Previous page");
    assert!(labels(&w).iter().any(|label| label == "    body"));
    w.app.handle_ui_action(UiAction::ActionPaletteCancel);
    assert!(!w.app.state.action_palette.open);
    assert!(w.idle());
}

#[test]
fn phase_01_files_refreshes_cwd_and_retires_exited_panes() {
    use daedalus_proto::ServerEvent;
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Files")]);
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    w.app.handle_ui_action(UiAction::OpenFiles);
    let (ticket, ActionRequest::ListFiles { pane_id, .. }) = request(&w) else {
        panic!()
    };
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("", "old.txt", FileKind::File)),
    );
    choose(&mut w, "old.txt");
    let (old, _) = request(&w);
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::PaneStatusChanged {
            pane_id,
            status: PaneStatus::Idle,
            cwd: Some("/project/new".into()),
        }));
    let (ticket, ActionRequest::ListFiles { relative: None, .. }) = request(&w) else {
        panic!()
    };
    let stale = FileReply::Preview(FilePreview {
        text: Some("obsolete".into()),
        size: 8,
        truncated: false,
    });
    reply(&mut w, old, stale.clone());
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("new", "current.txt", FileKind::File)),
    );
    choose(&mut w, "current.txt");
    let (pending, _) = request(&w);
    w.app
        .handle_daemon_event(UiEvent::ServerEvent(ServerEvent::PaneExited {
            pane_id,
            exit_code: Some(0),
        }));
    reply(&mut w, pending, stale);
    assert!(!w.app.state.action_palette.open);
    assert!(w.app.state.panes.contains_key(&pane_id));
    assert!(
        !w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Files)
    );
}

#[test]
fn phase_02_changes_navigation() {
    use daedalus_proto::actions_v2::{ChangeSet, ChangedPath, DiffSection, LineCounts};
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Review")]);
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    w.app.handle_ui_action(UiAction::OpenFiles);
    let (ticket, _) = request(&w);
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("", "note", FileKind::File)),
    );
    assert!(!labels(&w).iter().any(|label| label == "Changes"));
    assert!(
        !w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Changes)
    );
    w.app.handle_daemon_event(UiEvent::ChangesCapability(true));
    assert!(
        w.app
            .state
            .global_palette_commands()
            .contains(&GlobalCommand::Changes)
    );
    choose(&mut w, "Follow focused pane");
    let (ticket, _) = request(&w);
    reply(
        &mut w,
        ticket,
        FileReply::Page(page("", "note", FileKind::File)),
    );
    choose(&mut w, "Changes");
    let (ticket, ActionRequest::ListChanges { pane_id, .. }) = request(&w) else {
        panic!()
    };
    reply(
        &mut w,
        ticket,
        FileReply::Changes(ChangeSet {
            relative: "project".into(),
            branch: Some("topic".into()),
            head: None,
            revision: "abc".into(),
            entries: vec![
                ChangedPath {
                    conflicted: true,
                    path: "blocked".into(),
                    old_path: None,
                    index: "U".into(),
                    worktree: "U".into(),
                    staged: None,
                    unstaged: None,
                },
                ChangedPath {
                    conflicted: false,
                    path: "new name".into(),
                    old_path: Some("original".into()),
                    index: "R".into(),
                    worktree: "M".into(),
                    staged: Some(LineCounts {
                        added: 1,
                        deleted: 2,
                    }),
                    unstaged: Some(LineCounts {
                        added: 2,
                        deleted: 1,
                    }),
                },
            ],
        }),
    );
    assert!(labels(&w).iter().any(|l| l.contains("topic")));
    assert_eq!(
        labels(&w)
            .iter()
            .filter(|label| label.contains("blocked"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["Unresolved conflict · blocked"]
    );
    assert!(
        labels(&w)
            .iter()
            .any(|l| l.contains("original") && l.contains("+1") && l.contains("-2"))
    );
    choose(&mut w, "Unstaged");
    let (
        ticket,
        ActionRequest::PreviewDiff {
            pane_id: target,
            section: DiffSection::Unstaged,
            path,
            revision,
            ..
        },
    ) = request(&w)
    else {
        panic!()
    };
    assert_eq!(pane_id, target);
    assert_eq!(path, "new name");
    assert_eq!(revision, "abc");
    reply(
        &mut w,
        ticket,
        FileReply::Preview(FilePreview {
            text: Some("+working".into()),
            truncated: false,
            size: 8,
        }),
    );
    assert!(labels(&w).contains(&"+working".to_string()));
    choose(&mut w, "Back to Changes");
    let (ticket, ActionRequest::ListChanges { .. }) = request(&w) else {
        panic!()
    };
    w.app.state.focus_role_shortcut(PaneRole::Service);
    w.app.handle_daemon_event(UiEvent::FilesRead {
        ticket,
        result: Err("obsolete".into()),
    });
    assert!(!w.app.state.action_palette.open);
}

#[test]
fn phase_03_commit_confirmation() {
    use daedalus_proto::actions_v2::{ChangeSet, ChangedPath};
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Review")]);
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    w.app.handle_daemon_event(UiEvent::ChangesCapability(true));
    w.app.handle_daemon_event(UiEvent::CommitCapability(true));
    w.app.open_review(daedalus_ui::state::FileChoice::Changes);
    let (ticket, _) = request(&w);
    reply(
        &mut w,
        ticket,
        FileReply::Changes(ChangeSet {
            relative: String::new(),
            branch: Some("topic".into()),
            head: None,
            revision: "abc".into(),
            entries: vec![ChangedPath {
                conflicted: false,
                path: "new file".into(),
                old_path: None,
                index: "?".into(),
                worktree: "?".into(),
                staged: None,
                unstaged: None,
            }],
        }),
    );
    choose(&mut w, "Commit all");
    choose(&mut w, "Review included");
    assert!(labels(&w)[0].contains("nonblank"));
    let draft = "é".repeat(2047);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery(draft.clone()));
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("界".into()));
    choose(&mut w, "Edit rejected");
    assert!(labels(&w)[0].contains("4096 UTF-8 bytes"));
    assert_eq!(w.app.state.action_palette.query, draft);
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("x".repeat(4097)));
    choose(&mut w, "Edit rejected");
    assert!(labels(&w)[0].contains("4096 UTF-8 bytes"));
    assert_eq!(w.app.state.action_palette.query, draft);
    w.app
        .handle_ui_action(UiAction::CommandPaletteText("ok".into()));
    choose(&mut w, "Review included");
    assert!(labels(&w).iter().any(|l| l.contains("new file")));
    assert_eq!(labels(&w)[0], "Cancel");
    choose(&mut w, "Confirm commit all");
    assert!(
        matches!(request(&w).1,ActionRequest::CommitAll{message,revision,confirmed:true,..} if revision=="abc" && message==format!("{draft}ok"))
    );
}

fn remote_review_fixture() -> (Workbench, uuid::Uuid, FileReply) {
    use daedalus_proto::actions_v2::{ChangeSet, ChangedPath, DiffSection::*};
    let mut w = Workbench::new();
    w.app.state.set_workspaces(vec![workspace("Review")]);
    w.app.state.remote_host = Some("My host".into());
    w.app.handle_daemon_event(UiEvent::FilesCapability(true));
    w.app.handle_daemon_event(UiEvent::ChangesCapability(true));
    w.app
        .handle_daemon_event(UiEvent::MachineCommitCapability(Some((
            uuid::Uuid::new_v4(),
            "node".into(),
        ))));
    let entry = |path: &str, status: &str| ChangedPath {
        conflicted: false,
        path: path.into(),
        old_path: None,
        index: status.into(),
        worktree: status.into(),
        staged: None,
        unstaged: None,
    };
    let changes = ChangeSet {
        relative: String::new(),
        branch: Some("topic".into()),
        head: None,
        revision: "abc".into(),
        entries: vec![entry("file", "M"), entry("new", "?")],
    };
    w.app.open_review(daedalus_ui::state::FileChoice::Changes);
    let (ticket, _) = request(&w);
    reply(&mut w, ticket, FileReply::Changes(changes.clone()));
    choose(&mut w, "Commit all");
    w.app
        .handle_ui_action(UiAction::CommandPaletteSetQuery("summary".into()));
    choose(&mut w, "Review machine commit");
    let UiCommand::ReviewMachineCommit { ticket, .. } = w.command() else {
        panic!()
    };
    let patches = [("file", Staged), ("file", Unstaged), ("new", Untracked)]
        .into_iter()
        .map(|(path, section)| {
            (
                path.into(),
                section,
                FilePreview {
                    text: Some("+line\n".into()),
                    size: 6,
                    truncated: false,
                },
            )
        })
        .collect();
    (
        w,
        ticket,
        FileReply::MachineReview {
            checkout: "/repo".into(),
            changes,
            patches,
        },
    )
}

#[test]
fn remote_review_complete_diff() {
    let (mut w, ticket, result) = remote_review_fixture();
    reply(&mut w, ticket, result);
    let rows = labels(&w).join("\n");
    for expected in [
        "My host",
        "node",
        "/repo",
        "topic",
        "abc",
        "summary",
        "Staged",
        "Unstaged",
        "Untracked",
    ] {
        assert!(rows.contains(expected));
    }
    assert_eq!(rows.matches("+line").count(), 3);
    choose(&mut w, "Confirm machine commit");
    assert!(matches!(w.command(),UiCommand::ConfirmMachineCommit{ticket:t} if t==ticket));
    assert!(w.idle());
    for missing in [true, false] {
        let (mut w, ticket, mut result) = remote_review_fixture();
        let FileReply::MachineReview { patches, .. } = &mut result else {
            panic!()
        };
        if missing {
            patches.pop();
        } else {
            patches[0].2.truncated = true;
        }
        reply(&mut w, ticket, result);
        assert!(!labels(&w).join("").contains("Confirm"));
    }
}

#[test]
fn remote_review_host_switch() {
    let (mut w, ticket, result) = remote_review_fixture();
    w.app
        .handle_daemon_event(UiEvent::MachineCommitCapability(None));
    reply(&mut w, ticket, result);
    assert!(!w.app.state.action_palette.open);
    assert!(matches!(w.command(),UiCommand::CancelMachineCommit{ticket:t} if t==ticket));
    assert!(w.idle());
    let (mut w, ticket, result) = remote_review_fixture();
    reply(&mut w, ticket, result);
    choose(&mut w, "Cancel");
    assert!(matches!(w.command(),UiCommand::CancelMachineCommit{ticket:t} if t==ticket));
    assert!(matches!(request(&w).1, ActionRequest::ListChanges { .. }));
    let (mut w, ticket, result) = remote_review_fixture();
    reply(&mut w, ticket, result);
    w.app
        .expire_machine_review(std::time::Instant::now() + std::time::Duration::from_secs(61));
    assert!(!labels(&w).join("").contains("Confirm"));
    assert!(matches!(w.command(), UiCommand::CancelMachineCommit { .. }));
    assert!(w.idle());
}

#[test]
fn remote_review_rejects_changed_credential_and_old_daemon() {
    let (mut w, ticket, result) = remote_review_fixture();
    reply(&mut w, ticket, result);
    w.app.config.auth_token = Some(uuid::Uuid::new_v4().to_string());
    choose(&mut w, "Confirm machine commit");
    assert!(matches!(w.command(), UiCommand::CancelMachineCommit { .. }));
    assert!(w.idle());

    let (mut w, _, result) = remote_review_fixture();
    w.app
        .handle_daemon_event(UiEvent::MachineCommitCapability(None));
    let FileReply::MachineReview { changes, .. } = result else {
        panic!()
    };
    w.app.open_review(daedalus_ui::state::FileChoice::Changes);
    assert!(matches!(w.command(), UiCommand::CancelMachineCommit { .. }));
    let (ticket, _) = request(&w);
    reply(&mut w, ticket, FileReply::Changes(changes));
    assert!(labels(&w).iter().any(|label| label.contains("unavailable")));
    assert!(!labels(&w).iter().any(|label| label.contains("Commit all")));
}

#[test]
fn remote_review_refuses_excessive_or_changed_content() {
    for changed in [true, false] {
        let (mut w, ticket, mut result) = remote_review_fixture();
        let FileReply::MachineReview {
            changes, patches, ..
        } = &mut result
        else {
            panic!()
        };
        if changed {
            changes.revision.push('x');
        } else {
            patches[0].2.text = Some("x".repeat(262144));
            patches[0].2.size = 262144;
        }
        reply(&mut w, ticket, result);
        assert!(matches!(w.command(), UiCommand::CancelMachineCommit { .. }));
        assert!(!labels(&w).join("").contains("Confirm"));
    }
}

#[test]
fn remote_review_close_and_resize_release_approval() {
    for close in [true, false] {
        let (mut w, ticket, result) = remote_review_fixture();
        reply(&mut w, ticket, result);
        if close {
            w.app.state.action_palette.close();
            w.app.expire_machine_review(std::time::Instant::now());
        } else {
            w.app.reflow_file_preview();
            assert!(!labels(&w).join("").contains("Confirm"));
        }
        assert!(matches!(w.command(), UiCommand::CancelMachineCommit { .. }));
        assert!(w.idle());
    }
}

#[test]
fn remote_review_late_reply_to_parked_host_is_ignored() {
    let (mut w, ticket, result) = remote_review_fixture();
    let app = &mut w.app;
    let previous = app.machines.generation;
    app.edit_machine(daedalus_proto::hosts::HostEdit::Add {
        name: "Other".into(),
        endpoint: "ssh://other".into(),
        token_env: None,
    })
    .unwrap();
    let other = app.machine_rows()[1].id;
    app.choose_machine(other, None, None, None);
    assert_ne!(app.machines.generation, previous);
    app.route_machine_event(
        previous,
        UiEvent::FilesRead {
            ticket,
            result: Ok(result),
        },
    );
    app.choose_machine(uuid::Uuid::nil(), None, None, None);
    assert_eq!(app.machines.generation, previous);
    assert!(!app.state.action_palette.open);
    assert!(matches!(w.command(),UiCommand::CancelMachineCommit{ticket:t} if t==ticket));
    assert!(w.idle());
}

#[test]
fn remote_review_confirm_then_close_warns_before_retry_even_after_a_switch() {
    for switch in [false, true] {
        let (mut w, ticket, result) = remote_review_fixture();
        reply(&mut w, ticket, result);
        choose(&mut w, "Confirm machine commit");
        assert!(matches!(w.command(),UiCommand::ConfirmMachineCommit { ticket:t } if t==ticket));
        let app = &mut w.app;
        let previous = app.machines.generation;
        app.state.action_palette.close();
        app.expire_machine_review(std::time::Instant::now());
        if switch {
            app.edit_machine(daedalus_proto::hosts::HostEdit::Add {
                name: "Other".into(),
                endpoint: "ssh://other".into(),
                token_env: None,
            })
            .unwrap();
            let other = app.machine_rows()[1].id;
            app.choose_machine(other, None, None, None);
            assert_ne!(app.machines.generation, previous);
        }
        let warning = |app: &DaedalusApp| {
            assert!(
                matches!(&app.state.toast.current,Some((message,true,_)) if message.contains("Refresh Changes") && message.contains("Git status") && message.contains("locks"))
            );
        };
        warning(app);
        app.route_machine_event(
            previous,
            UiEvent::FilesRead {
                ticket,
                result: Ok(FileReply::Committed("abc".into())),
            },
        );
        warning(app);
        assert!(!app.state.action_palette.open);
        assert!(w.idle());
    }
}

#[test]
fn remote_review_replacing_pending_commit_warns_and_ignores_late_reply() {
    let (mut w, ticket, result) = remote_review_fixture();
    reply(&mut w, ticket, result);
    choose(&mut w, "Confirm machine commit");
    assert!(matches!(w.command(),UiCommand::ConfirmMachineCommit { ticket:t } if t==ticket));
    w.app.open_review(daedalus_ui::state::FileChoice::Changes);
    let (new_ticket, _) = request(&w);
    assert_ne!(ticket, new_ticket);
    assert!(
        matches!(&w.app.state.toast.current,Some((message,true,_)) if message.contains("Git status"))
    );
    reply(&mut w, ticket, FileReply::Committed("abc".into()));
    assert_eq!(labels(&w), ["Loading…"]);
    assert!(w.idle());
}
