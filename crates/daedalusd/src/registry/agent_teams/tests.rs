use super::*;
use crate::registry::WorktreeRemoval;
use crate::shell_integration::ShellIntegration;
use crate::supervisor::{IsolationMode, Supervisor};
use daedalus_proto::PaneRole;
use daedalus_proto::actions::ActionOrigin;
use daedalus_proto::agent_bus::{Board, Reply as BusReply, Request};
use daedalus_proto::agent_plan::Command;
use daedalus_proto::agent_team::{AgentClient, AgentOutcome, Permissions, Place, Reply};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const SIZE: (u16, u16) = (80, 24);

/// A git checkout registered as a workspace whose `PATH` starts with a folder of fake
/// clients. Each fake client writes its folder and arguments to `out/<pid>` and waits.
struct Fixture {
    registry: Arc<Registry>,
    workspace: WorkspaceId,
    checkout: PathBuf,
    bin: PathBuf,
    _dirs: Vec<TempDir>,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

impl Fixture {
    async fn new(clients: &[AgentClient]) -> Self {
        let runtime = TempDir::new().unwrap();
        let checkout = TempDir::new().unwrap();
        let bin = TempDir::new().unwrap();
        let worktrees = TempDir::new().unwrap();
        git(checkout.path(), &["init", "-q", "-b", "main"]);
        git(
            checkout.path(),
            &["commit", "-q", "--allow-empty", "-m", "start"],
        );
        std::fs::create_dir(bin.path().join("out")).unwrap();
        let registry = Registry::new(
            Supervisor::with_mode(IsolationMode::PgidFallback),
            ShellIntegration::prepare(runtime.path()).unwrap(),
            tokio::sync::broadcast::channel(16).0,
        );
        registry.set_worktrees_dir(worktrees.path().to_path_buf());
        let path = format!("{}:/usr/bin:/bin", bin.path().display());
        let workspace = registry
            .create_workspace(
                "repo".into(),
                checkout.path().to_path_buf(),
                HashMap::from([("PATH".to_owned(), path)]),
            )
            .await
            .unwrap()
            .id;
        let fixture = Self {
            registry: Arc::new(registry),
            workspace,
            checkout: checkout.path().canonicalize().unwrap(),
            bin: bin.path().to_path_buf(),
            _dirs: vec![runtime, checkout, bin, worktrees],
        };
        for client in clients {
            fixture.install(*client);
        }
        fixture
    }

    fn install(&self, client: AgentClient) {
        let script = self.bin.join(client.id());
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nout={out}/$$\n{{ printf '%s\\0' \"$(pwd -P)\"; \
                 for a in \"$@\"; do printf '%s\\0' \"$a\"; done; }} > $out.tmp\n\
                 mv $out.tmp $out\nexec sleep 60\n",
                out = self.bin.join("out").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn uninstall(&self, client: AgentClient) {
        std::fs::remove_file(self.bin.join(client.id())).unwrap();
    }

    /// The folder and arguments of the fake client started for `name`.
    async fn launched(&self, name: &str) -> (PathBuf, Vec<String>) {
        let marker = format!("You are {name} on");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            for entry in std::fs::read_dir(self.bin.join("out")).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some() {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let mut fields: Vec<String> = text.split('\0').map(str::to_owned).collect();
                fields.pop();
                if fields.iter().any(|field| field.contains(&marker)) {
                    let cwd = PathBuf::from(fields.remove(0));
                    return (cwd, fields);
                }
            }
            assert!(Instant::now() < deadline, "{name} never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn agent_panes(&self) -> Vec<PaneId> {
        let workspaces = self.registry.workspaces.read().await;
        let panes = self.registry.panes.read().await;
        workspaces[&self.workspace]
            .pane_ids
            .iter()
            .filter(|pane| panes.get(pane).is_some_and(|p| p.role() == PaneRole::Agent))
            .copied()
            .collect()
    }

    async fn board(&self) -> Board {
        let BusReply::Board(board) = self
            .registry
            .agent_bus(self.workspace, Request::Board)
            .await
            .unwrap()
        else {
            panic!("expected a board");
        };
        board
    }

    fn worktree_list(&self) -> String {
        git(&self.checkout, &["worktree", "list", "--porcelain"])
    }

    fn team_branches(&self) -> String {
        git(&self.checkout, &["branch", "--list", "team/*"])
    }

    /// Makes the next team op `matches` accepts fail.
    fn fail_team_op(&self, matches: fn(&TeamOp) -> bool) {
        *self.registry.team_op_fault.lock().unwrap() = Some(matches);
    }

    /// Whether the op set up with [`Self::fail_team_op`] was tried and failed.
    fn team_op_failed(&self) -> bool {
        self.registry.team_op_fault.lock().unwrap().is_none()
    }

    async fn close(self) {
        self.registry.close_all().await;
    }
}

fn agent(name: &str, client: AgentClient, place: Place) -> AgentSpec {
    AgentSpec {
        name: name.into(),
        role: name
            .trim_end_matches(|c: char| c == '-' || c.is_ascii_digit())
            .into(),
        client,
        model: None,
        place,
        permissions: Permissions::ClientDefault,
        orchestrator: false,
    }
}

fn lead() -> AgentSpec {
    AgentSpec {
        orchestrator: true,
        model: Some(" opus ".into()),
        ..agent("lead", AgentClient::Claude, Place::Shared)
    }
}

fn started(reply: &Reply) -> (Option<agent_team::Team>, &[AgentOutcome], Option<&str>) {
    let Reply::Started {
        team,
        outcomes,
        goal_error,
        ..
    } = reply
    else {
        panic!("expected a start reply, got {reply:?}");
    };
    (team.clone(), outcomes, goal_error.as_deref())
}

fn team_error(reply: &Reply) -> Option<&str> {
    let Reply::Started { team_error, .. } = reply else {
        panic!("expected a start reply, got {reply:?}");
    };
    team_error.as_deref()
}

fn errors(outcomes: &[AgentOutcome]) -> Vec<Option<&str>> {
    outcomes
        .iter()
        .map(|outcome| outcome.error.as_deref())
        .collect()
}

#[tokio::test]
async fn a_team_starts_joined_briefed_and_led() {
    let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Codex]).await;
    let reviewer = AgentSpec {
        model: Some("gpt-6.2-sol".into()),
        ..agent("reviewer", AgentClient::Codex, Place::Worktree)
    };
    let builder = |name: &str| AgentSpec {
        model: Some("sonnet".into()),
        ..agent(name, AgentClient::Claude, Place::Shared)
    };
    let agents = vec![lead(), builder("builder-1"), builder("builder-2"), reviewer];
    let reply = fixture
        .registry
        .team_start(
            fixture.workspace,
            "Build + review".into(),
            agents,
            Some(" Ship it ".into()),
            2,
            SIZE,
        )
        .await
        .unwrap();
    let (team, outcomes, goal_error) = started(&reply);
    assert_eq!(errors(outcomes), [None; 4]);
    assert_eq!(goal_error, None);
    let names = ["lead", "builder-1", "builder-2", "reviewer"];
    let team = team.unwrap();
    assert_eq!(team.members, names);
    assert_eq!(
        (team.name.as_str(), team.extra_agents, team.extra_used),
        ("Build + review", 2, 0)
    );
    assert_eq!(fixture.agent_panes().await.len(), 4);

    let board = fixture.board().await;
    assert_eq!(board.team.unwrap().members, names);
    assert_eq!(board.orchestrator.as_deref(), Some("lead"));
    for (name, client, model) in [
        ("lead", "claude", "opus"),
        ("builder-1", "claude", "sonnet"),
        ("builder-2", "claude", "sonnet"),
        ("reviewer", "codex", "gpt-6.2-sol"),
    ] {
        let member = board.participants.iter().find(|p| p.name == name).unwrap();
        assert!(member.online, "{name} is online");
        assert_eq!(member.client.as_deref(), Some(client));
        assert_eq!(member.model.as_deref(), Some(model));
        assert_eq!(
            member.role.as_deref(),
            Some(name.trim_end_matches(['-', '1', '2']))
        );
    }
    let reviewer = board
        .participants
        .iter()
        .find(|p| p.name == "reviewer")
        .unwrap();
    assert_eq!(reviewer.branch.as_deref(), Some("team/reviewer"));

    // Each client got its own brief as an argument, naming the roster, the goal and the lead.
    for name in names {
        let (cwd, args) = fixture.launched(name).await;
        let brief = args.last().unwrap();
        assert!(
            brief.starts_with(&format!("[daedalus] You are {name} on")),
            "{brief}"
        );
        assert!(brief.contains("Goal: \"Ship it\"."), "{brief}");
        if name == "reviewer" {
            let records = fixture.registry.team_store.worktrees(&fixture.checkout);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].branch, "team/reviewer");
            assert_eq!(records[0].base_branch, "main");
            assert_eq!(cwd, records[0].path.canonicalize().unwrap());
        } else {
            assert_eq!(cwd, fixture.checkout);
        }
        if name == "lead" {
            assert!(brief.contains("Lead: you."), "{brief}");
            assert!(
                brief.contains("builder-1 (Claude), builder-2 (Claude), reviewer (Codex)"),
                "{brief}"
            );
            assert!(
                brief.contains("up to 2 more agents: dae request-agent"),
                "{brief}"
            );
            assert_eq!(&args[..2], ["--model", "opus"]);
        } else {
            assert!(brief.contains("Lead: lead (Claude · opus)."), "{brief}");
            assert!(!brief.contains("dae request-agent"), "{brief}");
        }
    }
    assert!(fixture.team_branches().contains("team/reviewer"));

    let (plan, _) = fixture
        .registry
        .agent_plan(fixture.workspace, None)
        .await
        .unwrap();
    let plan = plan.board.active.unwrap();
    assert_eq!(plan.goal, "Ship it");
    assert_eq!(plan.lead, "lead");
    assert_eq!(plan.team, ["builder-1", "builder-2", "reviewer"]);

    assert_eq!(
        fixture
            .registry
            .team_start(
                fixture.workspace,
                "Again".into(),
                vec![builder("x")],
                None,
                2,
                SIZE
            )
            .await,
        Err(ProtoError::InvalidRequest(
            "A team is already running here. Use Add agents to the team.".into()
        ))
    );
    fixture.close().await;
}

#[tokio::test]
async fn starting_from_a_shape_with_an_over_long_name_is_refused() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    assert_eq!(
        fixture
            .registry
            .team_start(
                fixture.workspace,
                "x".repeat(65),
                vec![lead()],
                None,
                2,
                SIZE
            )
            .await,
        Err(ProtoError::InvalidRequest(
            "A shape name has at most 64 characters.".into()
        ))
    );
    assert!(fixture.board().await.participants.is_empty());
    fixture.close().await;
}

#[cfg(target_os = "linux")]
mod delivery {
    use super::*;
    use crate::agent_nudge::{BriefLaunch, runner::run_once};
    use crate::agent_teams::launch::{Launch, LaunchInput};
    use daedalus_proto::agent_bus::EventKind;
    use daedalus_proto::programs::{ProgramReadiness, SubmitKey};
    use tokio::time::{sleep, timeout};

    fn join(name: &str, pane: PaneId) -> Request {
        Request::Join {
            name: name.into(),
            pane,
            model: None,
            client: None,
            deliver_brief: false,
        }
    }

    async fn waiting_program(f: &Fixture, body: &str, brief: String, delay: u16) -> PaneId {
        let script = format!(
            r#"stty raw -echo
printf '\033]7501;state=idle\007'
{body}
IFS= read -r line
printf '%s\n' "$line" > received
IFS= read -r rest
:"#
        );
        let plan = Launch {
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            preset: "generic",
            typed_brief: Some(brief.clone()),
            input: LaunchInput {
                readiness: Some(ProgramReadiness::Status),
                submit_key: SubmitKey::CtrlJ,
                paste_delay_ms: delay,
                stop_key: None,
            },
        };
        let (pane, generation) = f
            .registry
            .spawn_agent_pane(f.workspace, &plan, f.checkout.clone(), 80, 24)
            .await
            .unwrap();
        f.registry
            .agent_bus(f.workspace, join("worker", pane.id))
            .await
            .unwrap();
        let launch = BriefLaunch {
            generation: generation.unwrap(),
            input: plan.input,
        };
        f.registry
            .with_nudges(|n| n.queue_brief(f.workspace, "worker", pane.id, brief, launch));
        let handle = f.registry.get_pane(pane.id).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while handle.summary().await.unwrap().program_status.is_none() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        pane.id
    }

    async fn check_next_line(f: &Fixture, pane: PaneId) {
        // A stale submit would terminate the first line before this marker.
        timeout(Duration::from_secs(4), async {
            f.registry
                .get_pane(pane)
                .await
                .unwrap()
                .send_input(b"marker\n".to_vec())
                .await
                .unwrap();
            loop {
                if let Ok(line) = std::fs::read_to_string(f.checkout.join("received"))
                    && line.ends_with('\n')
                {
                    assert!(
                        line.ends_with("marker\n"),
                        "unexpected submit before marker"
                    );
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn template_ready_once_leave_during_delay_cancels_submit_on_the_same_pane() {
        let f = Fixture::new(&[]).await;
        let pane =
            waiting_program(&f, "dd bs=1 count=1 of=pasted 2>/dev/null", "x".into(), 800).await;
        tokio::join!(run_once(&f.registry), async {
            timeout(Duration::from_secs(3), async {
                while std::fs::read(f.checkout.join("pasted")).unwrap_or_default() != b"x" {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            f.registry
                .agent_bus(
                    f.workspace,
                    Request::Leave {
                        name: "worker".into(),
                    },
                )
                .await
                .unwrap();
            f.registry
                .agent_bus(f.workspace, join("successor", pane))
                .await
                .unwrap();
        });
        check_next_line(&f, pane).await;
        f.close().await;
    }

    #[tokio::test]
    async fn template_ready_once_blocked_writer_expires_once_without_a_queued_submit() {
        let f = Fixture::new(&[]).await;
        let brief = "x".repeat(64000);
        let pane = waiting_program(
            &f,
            "while [ ! -f resume ]; do sleep 0.02; done",
            brief.clone(),
            0,
        )
        .await;
        timeout(Duration::from_secs(5), async {
            run_once(&f.registry).await;
            run_once(&f.registry).await;
        })
        .await
        .unwrap();
        let BusReply::Timeline { page } = f
            .registry
            .agent_bus(f.workspace, Request::Timeline { after: 0 })
            .await
            .unwrap()
        else {
            panic!("expected timeline")
        };
        let drafts = page.events.iter().filter(|e| {
            matches!(&e.kind, EventKind::BriefUndelivered { brief: text, .. } if text == &brief)
        });
        assert_eq!(drafts.count(), 1);
        std::fs::write(f.checkout.join("resume"), "").unwrap();
        check_next_line(&f, pane).await;
        f.close().await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn template_ready_once_delivers_one_combined_line_to_each_client() {
    let delayed = r#"readiness = "status"
submit_key = "ctrl-j"
paste_delay_ms = 25"#;
    // A terminal echo of the task itself can look like an approval request.
    // An immediate submit belongs to the same write as that task.
    for (executable, settings, task) in [
        ("local-agent", delayed, "Report gaps."),
        ("claude", delayed, "Report gaps."),
        ("codex", delayed, "Report gaps."),
        ("agy", delayed, "Report gaps."),
        ("claude", "", "Do not approve."),
        ("local-agent", r#"readiness = "status""#, "Do not approve."),
    ] {
        let fixture = Fixture::new(&[]).await;
        let script = fixture.bin.join(executable);
        std::fs::write(
            &script,
            r#"#!/bin/sh
printf '\033]7501;state=idle\007\033]7501;state=idle\007'
while IFS= read -r line; do
    printf '%s\n' "$line" >> received
    printf '\033]7501;state=idle\007'
done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = crate::manifest::parse_project_manifest(&format!(
            r#"
[[programs]]
id = "review"
icon = "R"
argv = ["{executable}"]
{settings}
[[role_templates]]
role = "inspect"
program = "review"
instructions = "Read the tests."
task = "{task}"
"#
        ))
        .unwrap()
        .workspace_manifest;
        let registry = &fixture.registry;
        registry
            .workspaces
            .write()
            .await
            .get_mut(&fixture.workspace)
            .unwrap()
            .manifest = Some(manifest);
        let mut spec = lead();
        spec.role = "template-inspect".into();
        spec.client = match executable {
            "agy" => AgentClient::Agy,
            "codex" => AgentClient::Codex,
            _ => AgentClient::Claude,
        };
        let reply = registry
            .team_start(fixture.workspace, String::new(), vec![spec], None, 0, SIZE)
            .await
            .unwrap();
        assert_eq!(errors(started(&reply).1), [None], "{reply:?}");
        let received = fixture.checkout.join("received");
        let deadline = Instant::now() + Duration::from_secs(5);
        let handle = registry
            .get_pane(started(&reply).1[0].pane.unwrap())
            .await
            .unwrap();
        while handle.summary().await.unwrap().program_status.is_none() {
            assert!(
                Instant::now() < deadline,
                "{executable} never signalled readiness"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        while !received.exists() {
            assert!(
                Instant::now() < deadline,
                "{executable} did not receive {task}"
            );
            crate::agent_nudge::runner::run_once(registry).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        crate::agent_nudge::runner::run_once(registry).await;
        let line = std::fs::read_to_string(received).unwrap();
        assert_eq!(line.lines().count(), 1);
        assert!(line.starts_with("[daedalus] "), "{line:?}");
        assert!(
            line.ends_with(&format!("Read the tests. First task: {task}\n")),
            "{line:?}"
        );
        fixture.close().await;
    }
}

#[tokio::test]
async fn an_agy_member_gets_the_planned_team_brief_typed() {
    let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Agy]).await;
    let agents = vec![
        lead(),
        agent("scout", AgentClient::Agy, Place::Shared),
        agent("builder", AgentClient::Claude, Place::Shared),
    ];
    let reply = fixture
        .registry
        .team_start(
            fixture.workspace,
            "".into(),
            agents,
            Some("Ship it".into()),
            1,
            SIZE,
        )
        .await
        .unwrap();
    let (team, outcomes, _) = started(&reply);
    assert_eq!(errors(outcomes), [None; 3]);
    assert_eq!(team.unwrap().name, "Team");
    let scout = fixture
        .board()
        .await
        .participants
        .into_iter()
        .find(|p| p.name == "scout")
        .unwrap();
    let queued = fixture.registry.with_nudges(|nudges| {
        nudges
            .queued_brief(fixture.workspace, "scout")
            .map(|(pane, text)| (pane, text.to_owned()))
    });
    let (pane, text) = queued.expect("the team brief waits to be typed");
    assert_eq!(pane, scout.pane);
    // The planned roster, not the board at join time: builder joined after scout.
    assert!(text.contains("You are scout on"), "{text}");
    assert!(text.contains("builder (Claude)"), "{text}");
    assert!(text.contains("Goal: \"Ship it\"."), "{text}");
    // Claude members get theirs on the command line, so nothing waits for them.
    assert!(
        fixture
            .registry
            .with_nudges(|n| n.queued_brief(fixture.workspace, "builder").is_none())
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_failed_agent_leaves_no_worktree_branch_or_terminal_and_the_rest_start() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let agents = vec![
        agent("builder-1", AgentClient::Claude, Place::Shared),
        agent("reviewer", AgentClient::Codex, Place::Worktree),
        agent("builder-2", AgentClient::Claude, Place::Worktree),
    ];
    let reply = fixture
        .registry
        .team_start(fixture.workspace, "Crew".into(), agents, None, 2, SIZE)
        .await
        .unwrap();
    let (team, outcomes, _) = started(&reply);
    let error = outcomes[1].error.as_deref().expect("the reviewer failed");
    assert!(
        error.contains("reviewer") && error.contains("codex"),
        "{error}"
    );
    assert_eq!(outcomes[0].error, None);
    assert_eq!(outcomes[2].error, None);
    assert_eq!(team.unwrap().members, ["builder-1", "builder-2"]);
    assert_eq!(fixture.agent_panes().await.len(), 2);
    let board = fixture.board().await;
    let names: Vec<_> = board.participants.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["builder-1", "builder-2"]);
    assert!(!fixture.worktree_list().contains("team-reviewer"));
    assert!(!fixture.team_branches().contains("team/reviewer"));
    assert!(fixture.team_branches().contains("team/builder-2"));
    let records = fixture.registry.team_store.worktrees(&fixture.checkout);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].agent, "builder-2");

    // A name taken between deriving it and joining: the pane and worktree go again.
    let panes = fixture.agent_panes().await;
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("builder-1", AgentClient::Claude, Place::Worktree)],
            SIZE,
        )
        .await
        .unwrap();
    let (_, outcomes, _) = started(&reply);
    let error = outcomes[0].error.as_deref().expect("the join failed");
    assert!(error.contains("builder-1"), "{error}");
    assert_eq!(fixture.agent_panes().await, panes);
    assert!(!fixture.worktree_list().contains("team-builder-1"));
    assert!(!fixture.team_branches().contains("team/builder-1"));
    assert_eq!(
        fixture
            .registry
            .team_store
            .worktrees(&fixture.checkout)
            .len(),
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn retry_failed_and_add_agents_join_the_running_team() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let reviewer = agent("reviewer", AgentClient::Codex, Place::Shared);
    let reply = fixture
        .registry
        .team_start(
            fixture.workspace,
            "Crew".into(),
            vec![lead(), reviewer.clone()],
            None,
            2,
            SIZE,
        )
        .await
        .unwrap();
    assert!(started(&reply).1[1].error.is_some());
    fixture.install(AgentClient::Codex);
    // Retry failed.
    let reply = fixture
        .registry
        .agents_start(fixture.workspace, vec![reviewer], SIZE)
        .await
        .unwrap();
    let (team, outcomes, _) = started(&reply);
    assert_eq!(errors(outcomes), [None]);
    assert_eq!(team.unwrap().members, ["lead", "reviewer"]);
    // Add agents to the team: not counted against the allowance.
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("docs", AgentClient::Claude, Place::Shared)],
            SIZE,
        )
        .await
        .unwrap();
    let team = started(&reply).0.unwrap();
    assert_eq!(team.members, ["lead", "reviewer", "docs"]);
    assert_eq!(team.extra_used, 0);
    // The new agent's brief names the board as it stands.
    let (_, args) = fixture.launched("docs").await;
    let brief = args.last().unwrap();
    assert!(brief.contains("Lead: lead (Claude · opus)."), "{brief}");
    assert!(brief.contains("reviewer (Codex)"), "{brief}");
    assert_eq!(
        fixture.board().await.team.unwrap().members,
        ["lead", "reviewer", "docs"]
    );
    fixture.close().await;

    // Add an agent without a team: no team, no membership.
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("solo", AgentClient::Claude, Place::Shared)],
            SIZE,
        )
        .await
        .unwrap();
    let (team, outcomes, _) = started(&reply);
    assert_eq!((team, errors(outcomes)), (None, vec![None]));
    let board = fixture.board().await;
    assert_eq!(board.team, None);
    assert_eq!(board.participants.len(), 1);
    fixture.close().await;
}

async fn request(fixture: &Fixture, role: &str, client: AgentClient) -> Uuid {
    fixture
        .registry
        .agent_bus(
            fixture.workspace,
            Request::RequestAgent {
                from: "lead".into(),
                role: role.into(),
                client,
                model: None,
                reason: "More hands.".into(),
            },
        )
        .await
        .unwrap();
    fixture.board().await.agent_requests.last().unwrap().id
}

#[tokio::test]
async fn a_failed_start_from_a_request_keeps_the_request_and_its_slot() {
    let fixture = Fixture::new(&[AgentClient::Claude, AgentClient::Codex]).await;
    fixture.uninstall(AgentClient::Codex);
    fixture
        .registry
        .team_start(
            fixture.workspace,
            "Crew".into(),
            vec![lead()],
            None,
            2,
            SIZE,
        )
        .await
        .unwrap();
    let first = request(&fixture, "Docs", AgentClient::Codex).await;
    let second = request(&fixture, "Tests", AgentClient::Claude).await;
    let reply = fixture
        .registry
        .agent_request_start(fixture.workspace, first, None, SIZE)
        .await
        .unwrap();
    let (_, outcomes, _) = started(&reply);
    assert!(outcomes[0].error.is_some());
    assert_eq!(outcomes[0].spec.name, "docs");
    let board = fixture.board().await;
    let waiting: Vec<_> = board.agent_requests.iter().map(|r| r.id).collect();
    assert_eq!(waiting, [first, second]);
    assert_eq!(board.team.unwrap().extra_used, 0);

    fixture.install(AgentClient::Codex);
    let reply = fixture
        .registry
        .agent_request_start(fixture.workspace, first, None, SIZE)
        .await
        .unwrap();
    let (team, outcomes, _) = started(&reply);
    assert_eq!(errors(outcomes), [None]);
    assert_eq!(outcomes[0].spec.client, AgentClient::Codex);
    let team = team.unwrap();
    assert_eq!(
        (team.members.as_slice(), team.extra_used),
        (&["lead".to_owned(), "docs".to_owned()][..], 1)
    );
    let board = fixture.board().await;
    assert_eq!(
        board
            .agent_requests
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [second]
    );
    let docs = board
        .participants
        .iter()
        .find(|p| p.name == "docs")
        .unwrap();
    assert_eq!(docs.role.as_deref(), Some("Docs"));

    assert_eq!(
        fixture
            .registry
            .agent_request_decline(fixture.workspace, second, Some("Not now.".into()))
            .await,
        Ok(Reply::Declined)
    );
    assert!(fixture.board().await.agent_requests.is_empty());
    fixture.close().await;
}

#[tokio::test]
async fn stop_team_during_a_start_waits_and_closes_every_agent_that_started() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let agents = vec![
        agent("builder-1", AgentClient::Claude, Place::Shared),
        agent("builder-2", AgentClient::Claude, Place::Worktree),
        agent("builder-3", AgentClient::Claude, Place::Worktree),
    ];
    let registry = Arc::clone(&fixture.registry);
    let workspace = fixture.workspace;
    let start = tokio::spawn(async move {
        registry
            .team_start(workspace, "Crew".into(), agents, None, 2, SIZE)
            .await
    });
    // Click Stop once the start holds the team lock and before it finishes.
    let deadline = Instant::now() + Duration::from_secs(10);
    while fixture.registry.team_lock_free(workspace) {
        assert!(Instant::now() < deadline, "the start never began");
        tokio::task::yield_now().await;
    }
    assert!(!start.is_finished());
    let registry = Arc::clone(&fixture.registry);
    let stop = tokio::spawn(async move { registry.team_stop(workspace).await });
    let started_reply = start.await.unwrap().unwrap();
    assert_eq!(errors(started(&started_reply).1), [None; 3]);
    let Reply::Stopped { outcomes } = stop.await.unwrap().unwrap() else {
        panic!("expected a stop reply");
    };
    let stopped: Vec<_> = outcomes
        .iter()
        .map(|o| (o.name.as_str(), o.kept_on_board.clone()))
        .collect();
    assert_eq!(
        stopped,
        [
            ("builder-1", None),
            ("builder-2", None),
            ("builder-3", None)
        ]
    );
    assert!(fixture.agent_panes().await.is_empty());
    let board = fixture.board().await;
    assert!(board.participants.is_empty());
    assert_eq!(board.team, None);
    // Worktrees are kept.
    assert_eq!(
        fixture
            .registry
            .team_store
            .worktrees(&fixture.checkout)
            .len(),
        2
    );
    assert!(fixture.team_branches().contains("team/builder-3"));
    fixture.close().await;
}

#[tokio::test]
async fn stop_team_keeps_plan_members_on_the_board_and_says_why() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    fixture
        .registry
        .team_start(
            fixture.workspace,
            "Crew".into(),
            vec![lead(), agent("builder", AgentClient::Claude, Place::Shared)],
            None,
            2,
            SIZE,
        )
        .await
        .unwrap();
    fixture
        .registry
        .agent_plan(
            fixture.workspace,
            Some((
                Command::Create {
                    plan_id: Uuid::new_v4(),
                    goal: "Ship it".into(),
                    lead: "lead".into(),
                    team: Vec::new(),
                },
                ActionOrigin::HumanAuthenticated,
            )),
        )
        .await
        .unwrap();
    let Reply::Stopped { outcomes } = fixture.registry.team_stop(fixture.workspace).await.unwrap()
    else {
        panic!("expected a stop reply");
    };
    assert_eq!(outcomes[0].name, "lead");
    let reason = outcomes[0]
        .kept_on_board
        .as_deref()
        .expect("the lead stays");
    assert!(reason.contains("plan"), "{reason}");
    assert_eq!(outcomes[1].name, "builder");
    assert_eq!(outcomes[1].kept_on_board, None);
    assert!(fixture.agent_panes().await.is_empty());
    let board = fixture.board().await;
    assert_eq!(board.team, None);
    let names: Vec<_> = board
        .participants
        .iter()
        .map(|p| (p.name.as_str(), p.online))
        .collect();
    assert_eq!(names, [("lead", false)]);
    assert_eq!(
        fixture.registry.team_stop(fixture.workspace).await,
        Err(ProtoError::InvalidRequest(
            "No team is running here.".into()
        ))
    );
    fixture.close().await;
}

/// Starts a team of `agents`, every one of which must start.
async fn crew(fixture: &Fixture, agents: Vec<AgentSpec>) {
    let reply = fixture
        .registry
        .team_start(fixture.workspace, "Crew".into(), agents, None, 2, SIZE)
        .await
        .unwrap();
    assert!(errors(started(&reply).1).iter().all(Option::is_none));
}

async fn stop(fixture: &Fixture) {
    fixture.registry.team_stop(fixture.workspace).await.unwrap();
}

fn worktree_of(fixture: &Fixture, agent: &str) -> PathBuf {
    fixture
        .registry
        .team_store
        .worktrees(&fixture.checkout)
        .into_iter()
        .find(|record| record.agent == agent)
        .unwrap_or_else(|| panic!("no worktree record for {agent}"))
        .path
}

async fn listed(fixture: &Fixture) -> Vec<agent_team::WorktreeStatus> {
    match fixture
        .registry
        .team_worktrees(fixture.workspace)
        .await
        .unwrap()
    {
        Reply::Worktrees { worktrees } => worktrees,
        other => panic!("expected worktrees, got {other:?}"),
    }
}

#[tokio::test]
async fn listing_worktrees_waits_for_registration_before_pruning() {
    let fixture = Fixture::new(&[]).await;
    let guard = fixture.registry.worktree_lock(&fixture.checkout).await;
    let mut listing = Box::pin(listed(&fixture));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut listing)
            .await
            .is_err()
    );
    drop(guard);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), listing)
            .await
            .unwrap()
            .is_empty()
    );
    fixture.close().await;
}

const PLAIN: Removal = Removal {
    reviewed_worktree: None,
    confirmed_changes: Vec::new(),
    close_agent: false,
    delete_branch: false,
    confirm_unmerged: false,
};

async fn remove(fixture: &Fixture, path: &Path, removal: Removal) -> Result<Reply, ProtoError> {
    fixture
        .registry
        .team_worktree_remove(fixture.workspace, path.to_path_buf(), removal)
        .await
}

fn removed_only(path: &Path) -> Reply {
    Reply::Removed {
        removed: vec![path.to_path_buf()],
        kept: Vec::new(),
    }
}

fn refused(text: &str) -> Result<Reply, ProtoError> {
    Err(ProtoError::InvalidRequest(text.into()))
}

/// Poll removal until it queues for registration. Tokio hands the lock to the
/// first waiter on drop, so try_lock fails before removal can run again.
async fn wait_for_registration<F: Future>(fixture: &Fixture, mut removal: std::pin::Pin<&mut F>) {
    let lock = &fixture.registry.create_lock;
    let mut guard = lock.lock().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            tokio::select! {
                biased;
                _ = &mut removal => panic!("removal finished before registration"),
                _ = tokio::time::sleep(Duration::from_millis(1)) => {}
            }
            drop(guard);
            let Ok(next) = lock.try_lock() else { break };
            guard = next;
        }
    })
    .await
    .expect("removal never waited for registration");
}

#[tokio::test]
async fn forced_removal_rechecks_changes_after_waiting_for_registration() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let path = worktree_of(&fixture, "builder");
    std::fs::write(path.join("known"), "known").unwrap();
    let request = Removal {
        confirmed_changes: vec!["known".into()],
        ..PLAIN
    };
    let mut removal = Box::pin(remove(&fixture, &path, request));
    wait_for_registration(&fixture, removal.as_mut()).await;
    std::fs::write(path.join("new"), "new").unwrap();
    assert_eq!(
        removal.await,
        refused(
            "The worktree for builder has uncommitted changes: known, new. Confirm to remove them."
        )
    );
    assert!(path.join("new").exists());
    fixture.close().await;
}

#[tokio::test]
async fn cleanup_rechecks_detached_commits_after_waiting_for_registration() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let path = worktree_of(&fixture, "builder");
    git(&path, &["checkout", "-q", "--detach"]);
    let mut cleanup = Box::pin(
        fixture
            .registry
            .team_worktree_remove_clean(fixture.workspace),
    );
    wait_for_registration(&fixture, cleanup.as_mut()).await;
    git(&path, &["commit", "-q", "--allow-empty", "-m", "late"]);
    let Reply::Removed { removed, kept } = cleanup.await.unwrap() else {
        panic!("expected cleanup result")
    };
    assert!(removed.is_empty());
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].path, path);
    assert!(kept[0].reason.contains("commits that are not in main"));
    assert_eq!(git(&path, &["log", "-1", "--format=%s"]).trim(), "late");
    fixture.close().await;
}

#[tokio::test]
async fn stale_registration_refuses_removal_before_closing_the_agent() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    let current = listed(&fixture).await.remove(0);
    let mut stale = agent_team::ReviewedWorktree::from(&current);
    stale.registration_id = Some(uuid::Uuid::new_v4());
    let removal = Removal {
        reviewed_worktree: Some(stale),
        close_agent: true,
        delete_branch: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &current.path, removal).await,
        refused("The worktree changed. Review it again before removing it.")
    );
    assert_eq!(fixture.agent_panes().await.len(), 1);
    assert!(current.path.exists());
    fixture.close().await;
}

#[tokio::test]
async fn removal_refuses_changes_the_confirmation_did_not_name() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let path = worktree_of(&fixture, "builder");
    std::fs::write(path.join("a.txt"), "a").unwrap();
    assert_eq!(listed(&fixture).await[0].changes, ["a.txt"]);
    // The person confirmed a.txt; b.txt appeared after that.
    std::fs::write(path.join("b.txt"), "b").unwrap();
    let only_a = Removal {
        confirmed_changes: vec!["a.txt".into()],
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, only_a).await,
        refused(
            "The worktree for builder has uncommitted changes: a.txt, b.txt. Confirm to remove them."
        )
    );
    assert!(path.join("b.txt").exists());

    // Past five paths the message counts the rest, but still names every new file.
    for name in ["c", "d", "e", "f", "g"] {
        std::fs::write(path.join(format!("{name}.txt")), name).unwrap();
    }
    let all_but_g = Removal {
        confirmed_changes: ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt"]
            .map(String::from)
            .into(),
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, all_but_g).await,
        refused(
            "The worktree for builder has uncommitted changes: a.txt, b.txt, c.txt, d.txt, g.txt, and 2 more. Confirm to remove them."
        )
    );
    assert!(path.exists());

    let everything = Removal {
        confirmed_changes: [
            "a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt", "g.txt",
        ]
        .map(String::from)
        .into(),
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, everything).await,
        Ok(removed_only(&path))
    );
    assert!(!path.exists());
    assert!(listed(&fixture).await.is_empty());
    // The branch is kept unless the person asks.
    assert!(fixture.team_branches().contains("team/builder"));
    fixture.close().await;
}

#[tokio::test]
async fn leaving_the_board_keeps_the_live_agents_worktree_until_its_pane_closes() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &f,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    let path = worktree_of(&f, "builder");
    let pane = f.board().await.participants[0].pane;
    f.registry
        .agent_bus(
            f.workspace,
            Request::Leave {
                name: "builder".into(),
            },
        )
        .await
        .unwrap();
    let reason = "An active agent uses this worktree. Close its terminal first.";
    assert_eq!(
        remove(
            &f,
            &path,
            Removal {
                close_agent: true,
                ..PLAIN
            }
        )
        .await,
        refused(reason)
    );
    assert_eq!(
        f.registry
            .team_worktree_remove_clean(f.workspace)
            .await
            .unwrap(),
        Reply::Removed {
            removed: vec![],
            kept: vec![agent_team::KeptWorktree {
                path: path.clone(),
                reason: reason.into()
            }],
        }
    );
    assert!(path.exists());
    assert_eq!(f.agent_panes().await, [pane]);
    f.registry.close_pane(pane).await.unwrap();
    assert_eq!(remove(&f, &path, PLAIN).await, Ok(removed_only(&path)));
    f.close().await;
}

#[tokio::test]
async fn worktree_removal_keeps_the_terminal_for_proposals_tasks_and_plans() {
    let f = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &f,
        vec![
            lead(),
            agent("builder", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    let path = worktree_of(&f, "builder");
    let close = || Removal {
        close_agent: true,
        ..PLAIN
    };
    let panes = f.agent_panes().await;
    let mut removal = Box::pin(remove(&f, &path, close()));
    wait_for_registration(&f, removal.as_mut()).await;
    // A proposal arrived after the board was read, before the terminal closed.
    let BusReply::Proposed { task } = f
        .registry
        .agent_bus(
            f.workspace,
            Request::Dispatch {
                from: "lead".into(),
                to: "builder".into(),
                goal: "Build".into(),
                done_when: "Built".into(),
                artifacts: vec![],
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected a proposal")
    };
    let busy = "Finish or cancel this participant's tasks and proposals before removing them";
    assert_eq!(removal.await, refused(busy));
    assert_eq!(f.agent_panes().await, panes);
    f.registry
        .agent_bus(f.workspace, Request::Approve { task: task.id })
        .await
        .unwrap();
    assert_eq!(remove(&f, &path, close()).await, refused(busy));
    assert_eq!(f.agent_panes().await, panes);
    f.registry
        .agent_bus(
            f.workspace,
            Request::Cancel {
                from: "lead".into(),
                task: task.id,
            },
        )
        .await
        .unwrap();
    f.registry
        .agent_plan(
            f.workspace,
            Some((
                Command::Create {
                    plan_id: Uuid::new_v4(),
                    goal: "Ship".into(),
                    lead: "lead".into(),
                    team: vec!["builder".into()],
                },
                ActionOrigin::HumanAuthenticated,
            )),
        )
        .await
        .unwrap();
    assert_eq!(
        remove(&f, &path, close()).await,
        refused("Close the active plan before removing one of its participants")
    );
    assert_eq!(f.agent_panes().await, panes);
    assert!(
        f.board()
            .await
            .participants
            .iter()
            .all(|member| member.online)
    );
    assert!(path.exists());
    f.close().await;
}

#[tokio::test]
async fn removing_a_worktree_of_an_agent_on_the_board_needs_close_agent() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            lead(),
            agent("builder", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    let path = worktree_of(&fixture, "builder");
    let status = &listed(&fixture).await[0];
    assert!(status.agent_on_board);
    assert_eq!(status.error, None);
    let board = fixture.board().await;
    let builder = board
        .participants
        .iter()
        .find(|p| p.name == "builder")
        .unwrap();
    assert_eq!(status.agent_pane, Some(builder.pane));
    let mut stale = agent_team::ReviewedWorktree::from(status);
    stale.agent_pane = Some(daedalus_proto::PaneId::new());
    let panes = fixture.agent_panes().await;
    let stale_close = Removal {
        close_agent: true,
        reviewed_worktree: Some(stale),
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, stale_close).await,
        refused("The agent's terminal changed. Review it again before removing it.")
    );
    assert_eq!(fixture.agent_panes().await, panes);
    assert!(path.exists());
    assert_eq!(
        remove(&fixture, &path, PLAIN).await,
        refused("builder is still on the board. Confirm closing its terminal first.")
    );
    assert!(path.exists());
    assert_eq!(fixture.agent_panes().await.len(), 2);

    // Every check runs before the terminal closes: an unconfirmed change leaves it open.
    std::fs::write(path.join("late.txt"), "late").unwrap();
    let unconfirmed = Removal {
        close_agent: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, unconfirmed).await,
        refused(
            "The worktree for builder has uncommitted changes: late.txt. Confirm to remove them."
        )
    );
    assert_eq!(fixture.agent_panes().await.len(), 2);
    assert!(
        fixture
            .board()
            .await
            .participants
            .iter()
            .any(|p| p.name == "builder" && p.online)
    );
    std::fs::remove_file(path.join("late.txt")).unwrap();

    let close = Removal {
        close_agent: true,
        reviewed_worktree: Some(status.into()),
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, close).await,
        Ok(removed_only(&path))
    );
    assert!(!path.exists());
    assert_eq!(fixture.agent_panes().await.len(), 1);
    let board = fixture.board().await;
    let names: Vec<_> = board.participants.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["lead"]);
    assert_eq!(board.team.unwrap().members, ["lead"]);

    // Only worktrees a team made here can be removed.
    assert_eq!(
        remove(&fixture, &fixture.checkout, PLAIN).await,
        refused(&format!(
            "{} is not a team worktree of this workspace.",
            fixture.checkout.display()
        ))
    );
    fixture.close().await;
}

#[tokio::test]
async fn an_unmerged_branch_is_deleted_only_after_confirmation() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            agent("builder", AgentClient::Claude, Place::Worktree),
            agent("scout", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    stop(&fixture).await;
    let builder = worktree_of(&fixture, "builder");
    std::fs::write(builder.join("work.txt"), "work").unwrap();
    git(&builder, &["add", "work.txt"]);
    git(&builder, &["commit", "-q", "-m", "work"]);
    let status = listed(&fixture).await;
    assert_eq!((status[0].ahead, status[0].merged), (1, false));

    let delete = Removal {
        delete_branch: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &builder, delete).await,
        refused("team/builder is not merged into main. Confirm to delete it anyway.")
    );
    assert!(builder.exists());
    assert!(fixture.team_branches().contains("team/builder"));
    let confirmed = Removal {
        delete_branch: true,
        confirm_unmerged: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &builder, confirmed).await,
        Ok(removed_only(&builder))
    );
    assert!(!builder.exists());
    assert!(!fixture.team_branches().contains("team/builder"));

    // A branch with nothing beyond its base needs no confirmation.
    let scout = worktree_of(&fixture, "scout");
    let delete = Removal {
        delete_branch: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &scout, delete).await,
        Ok(removed_only(&scout))
    );
    assert!(!fixture.team_branches().contains("team/scout"));
    fixture.close().await;
}

#[tokio::test]
async fn confirming_branch_deletion_does_not_discard_detached_commits() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let builder = worktree_of(&fixture, "builder");
    git(
        &builder,
        &["commit", "-q", "--allow-empty", "-m", "branch work"],
    );
    git(&builder, &["checkout", "-q", "--detach"]);
    git(
        &builder,
        &["commit", "-q", "--allow-empty", "-m", "detached work"],
    );
    let detached = git(&builder, &["rev-parse", "HEAD"]);
    let delete = || Removal {
        delete_branch: true,
        confirm_unmerged: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &builder, delete()).await,
        refused(
            "The worktree for builder has 1 commit on no branch. Run `git branch saved-work HEAD` in the worktree with an unused branch name, then retry."
        )
    );
    assert!(fixture.team_branches().contains("team/builder"));
    git(&builder, &["branch", "saved-work", "HEAD"]);
    assert_eq!(
        remove(&fixture, &builder, delete()).await,
        Ok(removed_only(&builder))
    );
    assert_eq!(
        git(&fixture.checkout, &["rev-parse", "saved-work"]),
        detached
    );
    assert!(!fixture.team_branches().contains("team/builder"));
    fixture.close().await;
}

#[tokio::test]
async fn commits_on_a_detached_head_are_removed_only_after_confirmation() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            agent("builder", AgentClient::Claude, Place::Worktree),
            agent("scout", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    stop(&fixture).await;
    let builder = worktree_of(&fixture, "builder");
    git(&builder, &["checkout", "-q", "--detach"]);
    git(
        &builder,
        &["commit", "-q", "--allow-empty", "-m", "detached work"],
    );
    assert_eq!(
        remove(&fixture, &builder, PLAIN).await,
        refused(
            "The worktree for builder has 1 commit on no branch. Run `git branch saved-work HEAD` in the worktree with an unused branch name, then retry."
        )
    );
    assert!(builder.exists());
    let confirmed = Removal {
        confirm_unmerged: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &builder, confirmed).await,
        Ok(removed_only(&builder))
    );
    assert!(!builder.exists());
    assert!(fixture.team_branches().contains("team/builder"));

    // Commits on the branch stay with the kept branch, so they need no confirmation.
    let scout = worktree_of(&fixture, "scout");
    git(&scout, &["commit", "-q", "--allow-empty", "-m", "work"]);
    assert_eq!(
        remove(&fixture, &scout, PLAIN).await,
        Ok(removed_only(&scout))
    );
    assert!(fixture.team_branches().contains("team/scout"));
    fixture.close().await;
}

#[tokio::test]
async fn remove_all_clean_skips_dirty_worktrees_and_agents_on_the_board() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            agent("one", AgentClient::Claude, Place::Worktree),
            agent("two", AgentClient::Claude, Place::Worktree),
            agent("three", AgentClient::Claude, Place::Worktree),
            agent("five", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    stop(&fixture).await;
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("four", AgentClient::Claude, Place::Worktree)],
            SIZE,
        )
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    let [one, two, three, four, five] =
        ["one", "two", "three", "four", "five"].map(|a| worktree_of(&fixture, a));
    std::fs::write(two.join("draft.txt"), "draft").unwrap();
    // A commit ahead of the base is not clean, on the branch or on a detached HEAD, where
    // removing the worktree would lose it.
    git(&three, &["commit", "-q", "--allow-empty", "-m", "work"]);
    git(&five, &["checkout", "-q", "--detach"]);
    git(
        &five,
        &["commit", "-q", "--allow-empty", "-m", "detached work"],
    );

    let reply = fixture
        .registry
        .team_worktree_remove_clean(fixture.workspace)
        .await
        .unwrap();
    let kept = |path: &PathBuf, reason: &str| agent_team::KeptWorktree {
        path: path.clone(),
        reason: reason.into(),
    };
    assert_eq!(
        reply,
        Reply::Removed {
            removed: vec![one.clone()],
            kept: vec![
                kept(&two, "The worktree for two has uncommitted changes."),
                kept(
                    &three,
                    "The worktree for three has commits that are not in main."
                ),
                kept(
                    &five,
                    "The worktree for five has commits that are not in main."
                ),
                kept(&four, "four is still on the board."),
            ],
        }
    );
    assert!(!one.exists());
    assert!(two.join("draft.txt").exists() && three.exists() && four.exists() && five.exists());
    let left: Vec<_> = listed(&fixture)
        .await
        .into_iter()
        .map(|s| s.agent)
        .collect();
    assert_eq!(left, ["two", "three", "five", "four"]);
    fixture.close().await;
}

#[tokio::test]
async fn the_list_forgets_vanished_worktrees_and_shows_broken_ones() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            agent("gone", AgentClient::Claude, Place::Worktree),
            agent("broken", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    stop(&fixture).await;
    let gone = worktree_of(&fixture, "gone");
    let broken = worktree_of(&fixture, "broken");
    git(
        &fixture.checkout,
        &["worktree", "remove", gone.to_str().unwrap()],
    );
    // The base branch the record names no longer exists.
    git(&fixture.checkout, &["branch", "-m", "main", "trunk"]);
    let status = listed(&fixture).await;
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].path, broken);
    let error = status[0]
        .error
        .as_deref()
        .expect("the entry carries its error");
    assert!(error.contains("main"), "{error}");
    assert_eq!(
        fixture
            .registry
            .team_store
            .worktrees(&fixture.checkout)
            .len(),
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn worktree_records_reappear_when_the_folder_is_opened_again() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    let path = worktree_of(&fixture, "builder");
    let (result, committed) = fixture
        .registry
        .close_workspace_with_team(fixture.workspace, false, WorktreeRemoval::Keep, false, None)
        .await;
    assert_eq!((result, committed), (Ok(()), true));
    assert!(path.exists());
    assert!(
        !fixture
            .registry
            .team_locks
            .lock()
            .unwrap()
            .contains_key(&fixture.workspace),
        "the closed workspace's team lock is dropped"
    );

    let again = fixture
        .registry
        .create_workspace("again".into(), fixture.checkout.clone(), HashMap::new())
        .await
        .unwrap()
        .id;
    let Reply::Worktrees { worktrees } = fixture.registry.team_worktrees(again).await.unwrap()
    else {
        panic!("expected worktrees");
    };
    assert_eq!(worktrees.len(), 1);
    assert_eq!(worktrees[0].path, path);
    assert_eq!(worktrees[0].agent, "builder");
    assert!(!worktrees[0].agent_on_board);
    fixture.close().await;
}

#[tokio::test]
async fn close_linked_group_reviews_the_running_team_and_keeps_its_worktree() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            lead(),
            agent("builder", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    let linked = worktree_of(&fixture, "builder");
    let registry = &fixture.registry;
    registry
        .create_workspace("builder".into(), linked.clone(), HashMap::new())
        .await
        .unwrap();
    let before = fixture.board().await.team.unwrap();
    let (result, committed) = registry
        .close_workspace_with_team(fixture.workspace, false, WorktreeRemoval::Keep, true, None)
        .await;
    assert!(result.is_err());
    assert!(!committed);
    assert_eq!(fixture.board().await.team.as_ref(), Some(&before));
    assert_eq!(fixture.agent_panes().await.len(), 2);

    let review = registry
        .preview_close_group(fixture.workspace)
        .await
        .unwrap()
        .unwrap();
    let primary = review
        .members
        .iter()
        .find(|member| member.id == fixture.workspace)
        .unwrap();
    assert_eq!(primary.team.as_ref(), Some(&before));
    assert_eq!(primary.panes.len(), 2);
    tokio::time::timeout(
        Duration::from_secs(10),
        registry.close_workspace_group(&review),
    )
    .await
    .expect("group close must not re-enter lifecycle locks")
    .unwrap();
    assert!(registry.panes.read().await.is_empty());
    assert!(linked.is_dir());
    assert_eq!(worktree_of(&fixture, "builder"), linked);
    fixture.close().await;
}

#[tokio::test]
async fn close_workspace_cleanup_requires_a_reviewed_identity_and_current_eligibility() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        ["clean", "dirty", "unseen", "changed"]
            .map(|name| agent(name, AgentClient::Claude, Place::Worktree))
            .to_vec(),
    )
    .await;
    let clean = worktree_of(&fixture, "clean");
    let dirty = worktree_of(&fixture, "dirty");
    let unseen = worktree_of(&fixture, "unseen");
    let changed = worktree_of(&fixture, "changed");
    let mut review: Vec<_> = listed(&fixture)
        .await
        .iter()
        .filter(|status| status.agent != "unseen")
        .map(agent_team::ReviewedWorktree::from)
        .collect();
    review
        .iter_mut()
        .find(|item| item.agent == "changed")
        .unwrap()
        .created_at_ms = 0;
    std::fs::write(dirty.join("draft.txt"), "draft").unwrap();
    let (result, committed) = fixture
        .registry
        .close_workspace_with_team(
            fixture.workspace,
            false,
            WorktreeRemoval::Keep,
            true,
            Some(&review),
        )
        .await;
    assert_eq!((result, committed), (Ok(()), true));
    assert!(!clean.exists());
    assert!(dirty.join("draft.txt").exists());
    assert!(unseen.exists());
    assert!(changed.exists());
    fixture.close().await;
}

#[tokio::test]
async fn closing_a_workspace_stops_its_team_and_removes_clean_worktrees_when_asked() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![
            lead(),
            agent("clean", AgentClient::Claude, Place::Worktree),
            agent("dirty", AgentClient::Claude, Place::Worktree),
        ],
    )
    .await;
    let clean = worktree_of(&fixture, "clean");
    let dirty = worktree_of(&fixture, "dirty");
    std::fs::write(dirty.join("draft.txt"), "draft").unwrap();
    // The board goes with the workspace, so the stop shows in the ops it sends: every member
    // leaves, then the team record ends. That last op is made to fail, which the close
    // reports in its log and otherwise goes on from.
    fixture.fail_team_op(|op| matches!(op, TeamOp::End));
    let (result, _) = fixture
        .registry
        .close_workspace_with_team(fixture.workspace, false, WorktreeRemoval::Keep, true, None)
        .await;
    assert_eq!(result, Ok(()));
    assert!(fixture.team_op_failed(), "the team was stopped to its end");
    assert!(fixture.registry.panes.read().await.is_empty());
    assert!(!clean.exists());
    assert!(dirty.join("draft.txt").exists());
    let left: Vec<_> = fixture
        .registry
        .team_store
        .worktrees(&fixture.checkout)
        .into_iter()
        .map(|record| record.agent)
        .collect();
    assert_eq!(left, ["dirty"]);
    fixture.close().await;
}

#[tokio::test]
async fn a_close_that_would_be_refused_leaves_the_team_running() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    // A workspace on a linked worktree with local changes: removing it needs force.
    let parent = TempDir::new().unwrap();
    let linked = parent.path().join("linked");
    git(
        &fixture.checkout,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked",
            linked.to_str().unwrap(),
        ],
    );
    std::fs::write(linked.join("local.txt"), "local").unwrap();
    let path = format!("{}:/usr/bin:/bin", fixture.bin.display());
    let workspace = fixture
        .registry
        .create_workspace(
            "linked".into(),
            linked.clone(),
            HashMap::from([("PATH".to_owned(), path)]),
        )
        .await
        .unwrap()
        .id;
    let reply = fixture
        .registry
        .team_start(workspace, "Crew".into(), vec![lead()], None, 0, SIZE)
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);

    let (result, committed) = fixture
        .registry
        .close_workspace_with_team(workspace, false, WorktreeRemoval::Remove, false, None)
        .await;
    assert!(
        matches!(&result, Err(ProtoError::InvalidRequest(_))),
        "{result:?}"
    );
    assert!(!committed);
    let BusReply::Board(board) = fixture
        .registry
        .agent_bus(workspace, Request::Board)
        .await
        .unwrap()
    else {
        panic!("expected a board");
    };
    assert_eq!(board.team.unwrap().members, ["lead"]);
    assert!(board.participants.iter().all(|member| member.online));
    assert!(linked.join("local.txt").exists());
    fixture.close().await;
}

#[tokio::test]
async fn roles_named_team_or_person_start_under_names_that_are_not_reserved() {
    use daedalus_proto::agent_team::{RoleRow, derive_names};
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    // A name the person typed is refused before anything launches.
    let typed = AgentSpec {
        orchestrator: true,
        ..agent("team", AgentClient::Claude, Place::Shared)
    };
    assert_eq!(
        fixture
            .registry
            .team_start(fixture.workspace, "Crew".into(), vec![typed], None, 2, SIZE)
            .await,
        Err(ProtoError::InvalidRequest(
            "team is reserved. Choose another name.".into()
        ))
    );
    assert!(fixture.agent_panes().await.is_empty());

    let rows = [RoleRow {
        role: "Team".into(),
        client: AgentClient::Claude,
        model: None,
        count: 1,
        place: Place::Shared,
        permissions: Permissions::ClientDefault,
        orchestrator: true,
    }];
    let agents = derive_names(&rows, &|_| false);
    crew(&fixture, agents).await;
    fixture
        .registry
        .agent_bus(
            fixture.workspace,
            Request::RequestAgent {
                from: "team-1".into(),
                role: "Person".into(),
                client: AgentClient::Claude,
                model: None,
                reason: "More hands.".into(),
            },
        )
        .await
        .unwrap();
    let asked = fixture.board().await.agent_requests.last().unwrap().id;
    let reply = fixture
        .registry
        .agent_request_start(fixture.workspace, asked, None, SIZE)
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    let board = fixture.board().await;
    let mut names: Vec<_> = board.participants.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["person-1", "team-1"]);
    fixture.close().await;
}

#[tokio::test]
async fn a_request_edited_to_a_bad_model_is_refused_when_started_unchanged() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(&fixture, vec![lead()]).await;
    let asked = request(&fixture, "Docs", AgentClient::Claude).await;
    fixture
        .registry
        .agent_bus
        .edit_saved(fixture.workspace, |saved| {
            saved["agent_requests"][0]["model"] = "--dangerously-skip-permissions".into();
        });
    let refused = fixture
        .registry
        .agent_request_start(fixture.workspace, asked, None, SIZE)
        .await;
    assert_eq!(
        refused,
        Err(ProtoError::InvalidRequest(
            daedalus_proto::agent_team::MODEL_RULE.into()
        ))
    );
    // Nothing started and the request still waits.
    assert_eq!(fixture.agent_panes().await.len(), 1);
    let board = fixture.board().await;
    assert_eq!(
        board
            .agent_requests
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [asked]
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_request_whose_start_cannot_be_recorded_gives_its_agent_back() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(&fixture, vec![lead()]).await;
    let asked = request(&fixture, "Docs", AgentClient::Claude).await;
    fixture.fail_team_op(|op| matches!(op, TeamOp::RequestStarted { .. }));
    let reply = fixture
        .registry
        .agent_request_start(
            fixture.workspace,
            asked,
            Some(agent("docs", AgentClient::Claude, Place::Worktree)),
            SIZE,
        )
        .await
        .unwrap();
    assert!(fixture.team_op_failed());
    let (team, outcomes, _) = started(&reply);
    let error = outcomes[0].error.as_deref().expect("the start was undone");
    assert!(
        error.starts_with("docs was not kept because the request could not be marked as started: "),
        "{error}"
    );
    assert_eq!(team.unwrap().members, ["lead"]);
    // No agent, terminal, worktree or branch is left, and the request still waits with its
    // slot unused.
    assert_eq!(fixture.agent_panes().await.len(), 1);
    let board = fixture.board().await;
    let names: Vec<_> = board.participants.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["lead"]);
    assert_eq!(
        board
            .agent_requests
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [asked]
    );
    assert_eq!(board.team.unwrap().extra_used, 0);
    assert!(!fixture.team_branches().contains("team/docs"));
    assert!(
        fixture
            .registry
            .team_store
            .worktrees(&fixture.checkout)
            .is_empty()
    );

    // Started again, it counts once.
    let reply = fixture
        .registry
        .agent_request_start(fixture.workspace, asked, None, SIZE)
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    let team = fixture.board().await.team.unwrap();
    assert_eq!((team.members.len(), team.extra_used), (2, 1));
    fixture.close().await;
}

#[tokio::test]
async fn a_team_whose_record_cannot_be_written_still_reports_its_agents() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    fixture.fail_team_op(|op| matches!(op, TeamOp::Begin(_)));
    let reply = fixture
        .registry
        .team_start(
            fixture.workspace,
            "Crew".into(),
            vec![lead(), agent("builder", AgentClient::Claude, Place::Shared)],
            Some("Ship it".into()),
            0,
            SIZE,
        )
        .await
        .unwrap();
    assert!(fixture.team_op_failed());
    let (team, outcomes, goal_error) = started(&reply);
    assert_eq!(team, None);
    assert_eq!(errors(outcomes), [None, None]);
    assert_eq!(
        goal_error,
        Some("The team was not recorded, so the lead did not get the goal.")
    );
    let team_error = team_error(&reply).expect("the failure is reported");
    assert!(
        team_error.starts_with("The agents started, but the team was not recorded: "),
        "{team_error}"
    );
    assert_eq!(fixture.agent_panes().await.len(), 2);
    fixture.close().await;
}

#[tokio::test]
async fn a_team_not_recorded_without_a_goal_says_nothing_about_a_goal() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    fixture.fail_team_op(|op| matches!(op, TeamOp::Begin(_)));
    let reply = fixture
        .registry
        .team_start(
            fixture.workspace,
            "Crew".into(),
            vec![lead()],
            None,
            0,
            SIZE,
        )
        .await
        .unwrap();
    assert_eq!(started(&reply).2, None);
    assert!(team_error(&reply).is_some());
    fixture.close().await;
}

#[tokio::test]
async fn a_failed_join_keeps_a_participant_that_was_on_the_board_before_the_start() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    // docs joins outside any team, then its terminal closes: it stays on the board, offline.
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("docs", AgentClient::Claude, Place::Shared)],
            SIZE,
        )
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    for pane in fixture.agent_panes().await {
        fixture.registry.close_pane(pane).await.unwrap();
    }
    let offline = |board: &Board| {
        board
            .participants
            .iter()
            .map(|p| (p.name.clone(), p.online))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        offline(&fixture.board().await),
        [("docs".to_owned(), false)]
    );

    // A start under the same name reconnects docs, then cannot record it: the rollback
    // closes the new terminal but must not take the earlier docs off the board.
    fixture.fail_team_op(|op| matches!(op, TeamOp::Joined { .. }));
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("docs", AgentClient::Claude, Place::Shared)],
            SIZE,
        )
        .await
        .unwrap();
    assert!(fixture.team_op_failed());
    let error = errors(started(&reply).1)[0].expect("the start was undone");
    assert!(
        error.starts_with("docs could not join the team: "),
        "{error}"
    );
    assert!(fixture.agent_panes().await.is_empty());
    assert_eq!(
        offline(&fixture.board().await),
        [("docs".to_owned(), false)]
    );
    fixture.close().await;
}

#[tokio::test]
async fn a_failed_join_takes_a_participant_the_start_created_off_the_board() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    fixture.fail_team_op(|op| matches!(op, TeamOp::Joined { .. }));
    let reply = fixture
        .registry
        .agents_start(
            fixture.workspace,
            vec![agent("docs", AgentClient::Claude, Place::Worktree)],
            SIZE,
        )
        .await
        .unwrap();
    assert!(fixture.team_op_failed());
    assert!(errors(started(&reply).1)[0].is_some());
    assert!(fixture.agent_panes().await.is_empty());
    assert!(fixture.board().await.participants.is_empty());
    assert!(!fixture.team_branches().contains("team/docs"));
    fixture.close().await;
}

#[tokio::test]
async fn registered_checkout_blocks_manual_removal_before_the_agent_is_closed() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    let path = worktree_of(&fixture, "builder");
    fixture
        .registry
        .create_workspace("editor".into(), path.clone(), HashMap::new())
        .await
        .unwrap();
    let removal = Removal {
        close_agent: true,
        delete_branch: true,
        ..PLAIN
    };
    assert_eq!(
        remove(&fixture, &path, removal).await,
        refused("Another workspace uses it.")
    );
    assert_eq!(fixture.agent_panes().await.len(), 1);
    assert!(path.exists());
    fixture.close().await;
}

#[tokio::test]
async fn registered_subfolder_survives_bulk_and_after_close_cleanup() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let path = worktree_of(&fixture, "builder");
    let nested = path.join("nested");
    std::fs::create_dir(&nested).unwrap();
    fixture
        .registry
        .create_workspace("editor".into(), nested.clone(), HashMap::new())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .registry
            .team_worktree_remove_clean(fixture.workspace)
            .await
            .unwrap(),
        Reply::Removed {
            removed: vec![],
            kept: vec![agent_team::KeptWorktree {
                path: path.clone(),
                reason: "Another workspace uses it.".into(),
            }],
        }
    );
    let (result, _) = fixture
        .registry
        .close_workspace_with_team(fixture.workspace, false, WorktreeRemoval::Keep, true, None)
        .await;
    assert_eq!(result, Ok(()));
    assert!(nested.is_dir());
    assert_eq!(worktree_of(&fixture, "builder"), path);
    fixture.close().await;
}

#[tokio::test]
async fn remove_all_clean_keeps_a_worktree_another_workspace_on_the_same_root_uses() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let path = format!("{}:/usr/bin:/bin", fixture.bin.display());
    let other = fixture
        .registry
        .create_workspace(
            "repo again".into(),
            fixture.checkout.clone(),
            HashMap::from([("PATH".to_owned(), path)]),
        )
        .await
        .unwrap()
        .id;
    let reply = fixture
        .registry
        .agents_start(
            other,
            vec![agent("scout", AgentClient::Claude, Place::Worktree)],
            SIZE,
        )
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    crew(
        &fixture,
        vec![agent("one", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let [scout, one] = ["scout", "one"].map(|a| worktree_of(&fixture, a));

    let reply = fixture
        .registry
        .team_worktree_remove_clean(fixture.workspace)
        .await
        .unwrap();
    assert_eq!(
        reply,
        Reply::Removed {
            removed: vec![one.clone()],
            kept: vec![agent_team::KeptWorktree {
                path: scout.clone(),
                reason: "Another workspace uses it.".into(),
            }],
        }
    );
    assert!(scout.exists() && !one.exists());
    fixture.close().await;
}

#[tokio::test]
async fn removing_one_worktree_is_refused_while_another_workspace_on_the_same_root_uses_it() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let path = format!("{}:/usr/bin:/bin", fixture.bin.display());
    let other = fixture
        .registry
        .create_workspace(
            "repo again".into(),
            fixture.checkout.clone(),
            HashMap::from([("PATH".to_owned(), path)]),
        )
        .await
        .unwrap()
        .id;
    let reply = fixture
        .registry
        .agents_start(
            other,
            vec![agent("scout", AgentClient::Claude, Place::Worktree)],
            SIZE,
        )
        .await
        .unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    let scout = worktree_of(&fixture, "scout");

    let error = remove(&fixture, &scout, PLAIN).await.unwrap_err();
    assert!(
        message(error).contains("Another workspace uses it."),
        "single remove must refuse"
    );
    assert!(scout.exists());
    fixture.close().await;
}

#[tokio::test]
async fn a_detached_head_whose_commits_are_on_a_branch_is_removed_without_confirmation() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    crew(
        &fixture,
        vec![agent("scout", AgentClient::Claude, Place::Worktree)],
    )
    .await;
    stop(&fixture).await;
    let scout = worktree_of(&fixture, "scout");
    git(&scout, &["commit", "-q", "--allow-empty", "-m", "work"]);
    // The commit is on team/scout, which the removal keeps, so nothing is lost.
    git(&scout, &["checkout", "-q", "--detach"]);
    assert_eq!(
        remove(&fixture, &scout, PLAIN).await,
        Ok(removed_only(&scout))
    );
    assert!(fixture.team_branches().contains("team/scout"));
    fixture.close().await;
}

#[tokio::test]
async fn remove_all_clean_waits_for_a_start_in_another_workspace_on_the_same_folder() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let path = format!("{}:/usr/bin:/bin", fixture.bin.display());
    let other = fixture
        .registry
        .create_workspace(
            "repo again".into(),
            fixture.checkout.clone(),
            HashMap::from([("PATH".to_owned(), path)]),
        )
        .await
        .unwrap()
        .id;
    // The start in the other workspace stops once scout's worktree is recorded, before scout
    // is on any board: the worktree looks clean and unused.
    let (reached, paused) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    *fixture.registry.start_pause.lock().unwrap() = Some((reached, released));
    let registry = Arc::clone(&fixture.registry);
    let start = tokio::spawn(async move {
        registry
            .agents_start(
                other,
                vec![agent("scout", AgentClient::Claude, Place::Worktree)],
                SIZE,
            )
            .await
    });
    paused.await.unwrap();
    let scout = worktree_of(&fixture, "scout");
    assert!(fixture.board().await.participants.is_empty());

    let registry = Arc::clone(&fixture.registry);
    let workspace = fixture.workspace;
    let mut remove =
        tokio::spawn(async move { registry.team_worktree_remove_clean(workspace).await });
    // Remove all clean waits for the start rather than removing its worktree.
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut remove)
            .await
            .is_err(),
        "Remove all clean ran during the start"
    );
    assert!(scout.exists());
    release.send(()).unwrap();
    let reply = start.await.unwrap().unwrap();
    assert_eq!(errors(started(&reply).1), [None]);
    assert_eq!(
        remove.await.unwrap().unwrap(),
        Reply::Removed {
            removed: Vec::new(),
            kept: vec![agent_team::KeptWorktree {
                path: scout.clone(),
                reason: "Another workspace uses it.".into(),
            }],
        }
    );
    assert!(scout.exists());
    fixture.close().await;
}

mod helpers;

#[tokio::test]
async fn ordinary_close_protects_another_workspaces_starting_and_live_agent() {
    let fixture = Fixture::new(&[AgentClient::Claude]).await;
    let (reached, paused) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    *fixture.registry.start_pause.lock().unwrap() = Some((reached, released));
    let start = crew(
        &fixture,
        vec![agent("builder", AgentClient::Claude, Place::Worktree)],
    );
    let check_registration = async {
        paused.await.unwrap();
        // Until the pane is visible, the same lock that serializes ordinary
        // removal must still protect the newly recorded checkout.
        assert!(fixture.agent_panes().await.is_empty());
        assert!(fixture.registry.create_lock.try_lock().is_err());
        release.send(()).unwrap();
    };
    tokio::join!(start, check_registration);
    let path = worktree_of(&fixture, "builder");
    let editor = fixture
        .registry
        .create_workspace("editor".into(), path.clone(), HashMap::new())
        .await
        .unwrap()
        .id;
    for removal in [WorktreeRemoval::Remove, WorktreeRemoval::Force] {
        let (result, committed) = fixture
            .registry
            .close_workspace_with_team(editor, false, removal, false, None)
            .await;
        assert!(
            matches!(result, Err(ProtoError::InvalidRequest(reason)) if reason.contains("An agent in another workspace"))
        );
        assert!(!committed);
        assert!(path.exists());
        assert_eq!(fixture.agent_panes().await.len(), 1);
    }
    stop(&fixture).await;
    fixture
        .registry
        .close_workspace(editor, false, WorktreeRemoval::Remove)
        .await
        .unwrap();
    assert!(!path.exists());
    fixture.close().await;
}
