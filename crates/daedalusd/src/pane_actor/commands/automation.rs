use super::*;
use daedalus_proto::PaneStatus;

fn invalid(message: &str) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}

pub(super) struct Launch {
    pub(super) id: Uuid,
    direct: bool,
    target: Option<Foreground>,
    shell_prompt: Option<u64>,
    executable: Option<String>,
    pub(super) submitted_prompt: u64,
    pub(super) delayed: bool,
    delivered: bool,
    quiet: bool,
    started: Instant,
    pub(super) preset: Option<String>,
}

impl Launch {
    pub(super) fn new(direct: bool, root: Option<&MonitorRoot>) -> Self {
        Self {
            id: Uuid::new_v4(),
            direct,
            target: root
                .and_then(Foreground::current)
                .filter(|p| !p.image.ends_with("systemd-run")),
            shell_prompt: None,
            executable: None,
            submitted_prompt: 0,
            delayed: false,
            delivered: false,
            quiet: false,
            started: Instant::now(),
            preset: None,
        }
    }

    pub(super) fn in_shell(&self) -> bool {
        self.shell_prompt.is_some()
    }

    pub(super) fn direct_id(
        &mut self,
        output: &PaneOutput,
        root: Option<&MonitorRoot>,
    ) -> Result<Uuid, ProtoError> {
        if !self.direct || output.role != PaneRole::Agent || output.tracker.prompt_revision() != 0 {
            return Err(rejected());
        }
        let current = root.and_then(Foreground::current).ok_or_else(rejected)?;
        if Some(current.pid) != root.and_then(MonitorRoot::live_pid) {
            return Err(rejected());
        }
        if self.target.is_none() && !current.image.ends_with("systemd-run") {
            self.target = Some(current.clone());
        }
        if self
            .target
            .as_ref()
            .is_some_and(|target| *target != current)
        {
            return Err(rejected());
        }
        Ok(self.id)
    }

    pub(super) fn shell_live(
        &mut self,
        output: &PaneOutput,
        root: Option<&MonitorRoot>,
        generation: Uuid,
    ) -> Result<bool, ProtoError> {
        if self.id != generation || self.shell_prompt != Some(output.tracker.prompt_revision()) {
            return Err(rejected());
        }
        let Some(current) = root.and_then(Foreground::current) else {
            // exec may straddle a sample. Only an unbound launch without
            // reported readiness can wait for another sample.
            if self.target.is_none()
                && output.tracker.program_status().is_none()
                && !output.observations.detector_seen
            {
                return Ok(false);
            }
            return Err(rejected());
        };
        if let Some(target) = self.target.as_ref() {
            if *target != current || output.tracker.status() != PaneStatus::Busy {
                return Err(rejected());
            }
        } else {
            if output.tracker.status() != PaneStatus::Busy
                || Some(current.pid) == root.and_then(MonitorRoot::live_pid)
                || current.image.ends_with("env")
            {
                return Ok(false);
            }
            if !self
                .executable
                .as_ref()
                .is_some_and(|program| current.matches_program(program))
            {
                if output.tracker.program_status().is_none() && !output.observations.detector_seen {
                    return Ok(false);
                }
                return Err(rejected());
            }
            self.target = Some(current);
        }
        Ok(true)
    }
}

impl PaneCommands {
    pub(in crate::pane_actor) fn bind_ready_alias(&mut self, output: &PaneOutput) {
        if self.launch.in_shell()
            && self.launch.target.is_none()
            && (output.tracker.program_status().is_some() || output.observations.detector_seen)
            && output.tracker.status() == PaneStatus::Busy
            && self
                .launch
                .shell_live(output, self.monitor_root.as_ref(), self.launch.id)
                != Ok(true)
        {
            // A report without a matching foreground cannot later be inherited.
            self.launch.id = Uuid::new_v4();
        }
    }

    pub(in crate::pane_actor) fn prompt_started(&mut self, output: &mut PaneOutput) {
        // A new semantic prompt ends any in-place launch. Capture the shell
        // now so a later start cannot consume a predecessor's prompt.
        if self.launch.in_shell() {
            output.observations.interrupt();
            output.detector = (output.role == PaneRole::Agent).then(AgentStateDetector::new);
            output.starting_alias = false;
            self.launch = Launch::new(false, self.monitor_root.as_ref());
        } else {
            self.launch.target = self.monitor_root.as_ref().and_then(Foreground::current);
        }
    }

    pub(super) fn verify_generation(
        &mut self,
        output: &PaneOutput,
        generation: Option<Uuid>,
    ) -> Result<Foreground, ProtoError> {
        if self.launch.direct {
            let id = self.launch.direct_id(output, self.monitor_root.as_ref())?;
            if generation.is_some_and(|g| g != id) {
                return Err(rejected());
            }
        } else if !self.launch.shell_live(
            output,
            self.monitor_root.as_ref(),
            generation.ok_or_else(rejected)?,
        )? {
            return Err(rejected());
        }
        self.launch.target.clone().ok_or_else(rejected)
    }

    pub(super) fn observed(
        &mut self,
        output: &PaneOutput,
        turn: Uuid,
    ) -> Result<ObservedTurn, ProtoError> {
        let Some(active) = output.observations.turn.as_ref().filter(|t| t.id == turn) else {
            return Ok(ObservedTurn::Replaced);
        };
        if self
            .verify_generation(output, Some(active.generation))
            .is_err()
        {
            return Ok(ObservedTurn::Replaced);
        }
        Ok(active.state)
    }

    pub(super) fn prepare(
        &mut self,
        output: &mut PaneOutput,
        generation: Option<Uuid>,
        request: &Dispatch,
        exited: bool,
    ) -> Result<(Vec<u8>, Proof), ProtoError> {
        if !pane_is_live(output.tracker.status(), exited)
            || self
                .written
                .as_ref()
                .is_some_and(|w| !w.load(Ordering::Acquire))
        {
            return Err(rejected());
        }
        let root = self.monitor_root.clone().ok_or_else(rejected)?;
        let target = if matches!(request, Dispatch::Start { .. }) {
            let current = Foreground::current(&root).ok_or_else(rejected)?;
            if self.launch.direct
                || !current.shell()
                || self.launch.target.as_ref() != Some(&current)
                || root.live_pid() != Some(current.pid)
                || self.guard.has_draft()
                || self.launch.submitted_prompt == output.tracker.prompt_revision()
                || output.tracker.empty_prompt().is_none()
            {
                return Err(invalid(
                    "An empty, verified interactive shell prompt is required.",
                ));
            }
            current
        } else {
            self.verify_generation(output, generation)?
        };
        let now = Instant::now();
        let data = match request {
            Dispatch::Start { command, .. } => {
                if command.trim().is_empty() || command.chars().any(char::is_control) {
                    return Err(invalid("Invalid shell command."));
                }
                generation.ok_or_else(rejected)?;
                format!("{command}\r").into_bytes()
            }
            Dispatch::Stop(data) => {
                if self.guard.has_draft() {
                    return Err(invalid("There is an unfinished draft."));
                }
                data.clone()
            }
            other => self.prepare_prompt(output, other, now)?,
        };
        Ok((data, Self::proof(output, root, Some(target))))
    }

    pub(super) fn proof(
        output: &PaneOutput,
        root: MonitorRoot,
        target: Option<Foreground>,
    ) -> Proof {
        let sequence = output.observations.sequence.clone();
        let captured = sequence.load(Ordering::Acquire);
        Proof {
            unread: output.observations.unread.clone(),
            root,
            target,
            sequence,
            captured,
        }
    }

    fn prepare_prompt(
        &self,
        output: &PaneOutput,
        request: &Dispatch,
        now: Instant,
    ) -> Result<Vec<u8>, ProtoError> {
        let detector = output.detector.as_ref().ok_or_else(rejected)?;
        let program = output.tracker.program_status().map(|s| s.state);
        let agent = detector.state();
        if detector.overridden()
            || matches!(program, Some(ProgramState::Error | ProgramState::Blocked))
            || matches!(agent, AgentState::Error | AgentState::WaitingForApproval)
        {
            return Err(invalid("Program is blocked or its state is overridden."));
        }
        let bracketed = output.tracker.engine().terminal_modes().bracketed_paste;
        if let Dispatch::Submit(key) = request {
            if !self.launch.delayed
                || output.paste_echo.is_some()
                || program == Some(ProgramState::Working)
            {
                return Err(rejected());
            }
            return Ok(key.bytes().to_vec());
        }
        self.guard.clean(self.last_input, now)?;
        let state = match program {
            Some(ProgramState::Working) => AgentState::Thinking,
            Some(ProgramState::Idle | ProgramState::Done) => AgentState::Idle,
            _ => agent,
        };
        match request {
            Dispatch::Prompt {
                text,
                readiness,
                submit,
            } => {
                let ready = match readiness {
                    Some(ProgramReadiness::Status) => program == Some(ProgramState::Idle),
                    Some(ProgramReadiness::Quiet) => {
                        now.saturating_duration_since(
                            output.last_output.unwrap_or(self.launch.started),
                        ) >= Duration::from_secs(10)
                    }
                    None => agent == AgentState::Idle,
                };
                if !ready || self.launch.delivered || state != AgentState::Idle {
                    return Err(invalid("Program is not ready for a launch prompt."));
                }
                let mut data = if readiness.is_none() {
                    prompt_bytes(text, &[], bracketed, self.launch_preset.as_deref())?
                } else {
                    checked_prompt(text, &[], bracketed)?
                };
                data.pop();
                if let Some(key) = submit {
                    data.extend_from_slice(key.bytes());
                }
                Ok(data)
            }
            Dispatch::Observe {
                expected,
                text,
                keys,
                ..
            } => {
                if output.observations.consumed
                    || state != *expected
                    || !matches!(expected, AgentState::Thinking | AgentState::Idle)
                {
                    return Err(invalid("The observed agent state no longer matches."));
                }
                let known = if self.launch.direct {
                    self.launch_preset.as_deref()
                } else {
                    self.launch.preset.as_deref()
                };
                if program.is_none()
                    && !self.launch.quiet
                    && (!output.observations.detector_seen
                        || !matches!(known, Some("codex" | "claude" | "agy")))
                {
                    return Err(invalid("No verified readiness signal for this program."));
                }
                checked_prompt(text, keys, bracketed)
            }
            _ => unreachable!(),
        }
    }

    /// Only the PTY writer can accept a dispatch. Until then its proposed
    /// turn, launch and draft must remain invisible to the rest of the pane.
    pub(super) fn commit_dispatch(
        &mut self,
        output: &mut PaneOutput,
        generation: Option<Uuid>,
        request: Dispatch,
    ) {
        let now = Instant::now();
        match request {
            Dispatch::Start {
                preset, executable, ..
            } => {
                self.launch.executable = Some(executable);
                self.launch.id = generation.expect("validated generation");
                self.launch.target = None;
                self.launch.submitted_prompt = output.tracker.prompt_revision();
                self.launch.shell_prompt = output.tracker.empty_prompt();
                let mut detector = AgentStateDetector::new();
                if let Some(provider) = &preset {
                    detector.configure(std::slice::from_ref(provider));
                }
                self.launch.preset = preset;
                output.detector = Some(detector);
                output.starting_alias = true;
                output.observations.detector_seen = false;
                output.observations.consumed = false;
                output.observations.interrupt();
                self.guard = Guard::default();
                self.last_input = None;
            }
            Dispatch::Stop(_) => {
                output.observations.interrupt();
                self.guard.attended(true);
            }
            Dispatch::Submit(_) => {
                self.launch.delayed = false;
                self.guard.submitted(now);
            }
            Dispatch::Prompt {
                readiness, submit, ..
            } => {
                self.launch.quiet = readiness == Some(ProgramReadiness::Quiet);
                self.launch.delayed = submit.is_none();
                self.launch.delivered = true;
                output.observations.interrupt();
                if submit.is_some() {
                    self.guard.submitted(now);
                } else {
                    self.guard.attended(false);
                }
            }
            Dispatch::Observe { turn, expected, .. } => {
                output.observations.consumed = true;
                output.observations.turn = Some(Turn {
                    id: turn,
                    generation: self.launch.id,
                    state: ObservedTurn::Pending,
                    working: expected == AgentState::Thinking,
                    program: output.tracker.program_status().is_some(),
                });
                self.guard.sent(turn, now);
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
async fn shell_agent_alias_writer_rejection_preserves_prompt_but_enter_consumes_it() {
    use crate::{
        event_broadcast::EventPublisher,
        shell_integration::ShellLaunchSpec,
        supervisor::{IsolationMode, Supervisor},
    };
    use daedalus_proto::{PaneId, WorkspaceId};
    let workspace = WorkspaceId::new();
    let id = PaneId::new();
    let mut spawned = Supervisor::with_mode(IsolationMode::PgidFallback)
        .spawn_pty(
            workspace,
            id,
            PaneRole::Agent,
            std::path::Path::new("/"),
            80,
            24,
            &ShellLaunchSpec {
                direct: false,
                program: "/bin/bash".into(),
                args: vec![
                    "-c".into(),
                    r"printf '\033]133;A\007ready> \033]133;B\007'; read -t 30 x".into(),
                ],
                extra_env: Default::default(),
            },
            &Default::default(),
        )
        .unwrap();
    let (writer, mut queue) = mpsc::channel(4);
    let mut output = PaneOutput::new(
        workspace,
        id,
        PaneRole::Agent,
        80,
        24,
        EventPublisher::new(tokio::sync::broadcast::channel(16).0),
        Default::default(),
    );
    let mut commands = PaneCommands::new(
        spawned.master,
        writer,
        None,
        PtySize::default(),
        spawned.handle.root_pid().map(MonitorRoot::new),
        false,
    );
    let prompt = b"\x1b]133;A\x07ready> \x1b]133;B\x07";
    // Sample the foreground only after Bash has exec'd and produced its prompt.
    let mut first_prompt = vec![0; prompt.len()];
    spawned.reader.read_exact(&mut first_prompt).unwrap();
    assert_eq!(first_prompt, prompt);
    output.feed(&first_prompt, &commands.write_tx);
    commands.prompt_started(&mut output);
    let start = || Dispatch::Start {
        command: "'prog'".into(),
        preset: None,
        executable: "prog".into(),
    };
    let generation = Uuid::new_v4();
    let (reply, rx) = oneshot::channel();
    let command = PaneCmd::Dispatch {
        generation: Some(generation),
        request: start(),
        reply,
    };
    let reject = async {
        let request = tokio::time::timeout(Duration::from_secs(2), queue.recv())
            .await
            .unwrap()
            .unwrap();
        let (proof, accepted) = request.proof.unwrap();
        proof.sequence.fetch_add(1, Ordering::Release);
        assert!(proof.verify().is_err());
        drop(accepted);
        let _ = request.reply.send(Err(rejected()));
    };
    tokio::join!(
        commands.handle(&mut output, command, &mut spawned.handle, false),
        reject
    );
    assert!(rx.await.unwrap().is_err());
    assert!(!commands.launch.in_shell());
    assert!(
        commands
            .prepare(&mut output, Some(generation), &start(), false)
            .is_ok()
    );

    // Simulate kernel acceptance before any echo, preexec marker or foreground change.
    let (reply, _) = oneshot::channel();
    commands
        .handle(
            &mut output,
            PaneCmd::SendInput {
                data: vec![13],
                reply,
            },
            &mut spawned.handle,
            false,
        )
        .await;
    queue
        .recv()
        .await
        .unwrap()
        .written
        .unwrap()
        .store(true, Ordering::Release);
    assert!(
        commands
            .prepare(&mut output, Some(generation), &start(), false)
            .is_err()
    );
    output.feed(prompt, &commands.write_tx);
    commands.prompt_started(&mut output);
    assert!(
        commands
            .prepare(&mut output, Some(generation), &start(), false)
            .is_ok()
    );
    commands.commit_dispatch(
        &mut output,
        Some(generation),
        Dispatch::Start {
            command: "'codex'".into(),
            preset: Some("codex".into()),
            executable: "codex".into(),
        },
    );
    output.feed(
        b"\x1b]133;C\x07starting\x1b]7501;state=working\x07",
        &commands.write_tx,
    );
    assert!(output.observations.detector_seen);
    let (reply, rx) = oneshot::channel();
    commands
        .handle(
            &mut output,
            PaneCmd::SetAgentState {
                state: AgentState::Idle,
                require_live: true,
                reply,
            },
            &mut spawned.handle,
            false,
        )
        .await;
    assert!(rx.await.unwrap().unwrap().is_some());
    let (reply, rx) = oneshot::channel();
    commands
        .handle(
            &mut output,
            PaneCmd::GetSummary { reply },
            &mut spawned.handle,
            false,
        )
        .await;
    let summary = rx.await.unwrap().0;
    assert_ne!(summary.agent_state, Some(AgentState::Idle));
    spawned.handle.teardown();
}
