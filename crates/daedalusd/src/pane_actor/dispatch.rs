//! Automation shares the PTY writer with attended input. Validate the target in
//! the actor and again when the writer reaches the request.
use super::*;
#[cfg(target_os = "linux")]
mod program;
#[cfg(windows)]
mod windows;
use daedalus_proto::{
    ObservedTurn, ProgramState,
    programs::{ProgramReadiness, SubmitKey},
};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Foreground {
    pub pid: u32,
    start: u128,
    #[cfg(target_os = "linux")]
    stack: u64,
    pub image: PathBuf,
}

impl Foreground {
    pub fn matches_program(&self, executable: &str) -> bool {
        #[cfg(target_os = "linux")]
        {
            program::matches(self.pid, &self.image, executable)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let path = std::path::Path::new(executable);
            if path.is_absolute() {
                path.canonicalize()
                    .is_ok_and(|expected| self.image == expected)
            } else {
                path.components().count() == 1 && self.image.file_name() == path.file_name()
            }
        }
    }

    pub fn shell(&self) -> bool {
        matches!(
            self.image.file_name().and_then(|s| s.to_str()),
            Some("bash" | "zsh")
        )
    }

    pub fn current(root: &MonitorRoot) -> Option<Self> {
        if !root.is_current() {
            return None;
        }
        #[cfg(windows)]
        let current = windows::sample(root)?;
        #[cfg(not(windows))]
        let current = Self::read(root.live_pid()?)?;
        // A newly forked PTY child can still have the daemon's image. Never
        // bind the launch to that transient process before exec completes.
        current.started().then_some(current)
    }

    fn started(&self) -> bool {
        std::env::current_exe().is_ok_and(|daemon| self.image != daemon)
    }

    #[cfg(target_os = "linux")]
    fn read(root: u32) -> Option<Self> {
        fn stat(pid: u32) -> Option<(u32, u128, u64)> {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
            if matches!(fields.next()?, "Z" | "X" | "T") {
                return None;
            }
            let foreground = fields.nth(4)?.parse().ok()?;
            let start = fields.nth(13)?.parse().ok()?;
            // Exec can preserve PID, birth time and even executable path.
            let stack = fields.nth(5)?.parse().ok()?;
            // During exec, startstack can still be the provisional argument
            // pointer. Wait until the kernel has installed the argument range.
            let args: u64 = fields.nth(19)?.parse().ok()?;
            let end: u64 = fields.next()?.parse().ok()?;
            (stack != 0 && args != 0 && stack != args && args < end)
                .then_some((foreground, start, stack))
        }
        let pid = stat(root)?.0;
        let (group, start, stack) = stat(pid)?;
        let image = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        (group == pid && stat(pid)? == (group, start, stack)).then_some(Self {
            pid,
            start,
            stack,
            image,
        })
    }

    #[cfg(target_os = "macos")]
    fn read(root: u32) -> Option<Self> {
        use libproc::{
            bsd_info::BSDInfo,
            proc_pid::{pidinfo, pidpath},
        };
        let pid = pidinfo::<BSDInfo>(root as i32, 0).ok()?.e_tpgid;
        let info = pidinfo::<BSDInfo>(pid as i32, 0).ok()?;
        let image = PathBuf::from(pidpath(pid as i32).ok()?);
        let start = (u128::from(info.pbi_start_tvsec) << 64) | u128::from(info.pbi_start_tvusec);
        (pid != 0 && info.e_tpgid == pid).then_some(Self { pid, start, image })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn read(_: u32) -> Option<Self> {
        None
    }
}

#[test]
fn foreground_identity_distinguishes_reused_pid() {
    let before = Foreground {
        pid: 123,
        start: 1,
        #[cfg(target_os = "linux")]
        stack: 42,
        image: "shell".into(),
    };
    let replacement = Foreground {
        start: 2,
        ..before.clone()
    };
    assert_ne!(before, replacement);
}

pub(super) fn rejected() -> ProtoError {
    ProtoError::InvalidRequest("The foreground program changed or cannot be verified.".into())
}

pub(super) struct Proof {
    pub root: MonitorRoot,
    pub target: Foreground,
    pub unread: Arc<std::sync::atomic::AtomicUsize>,
    pub sequence: Arc<AtomicU64>,
    pub captured: u64,
}

impl Proof {
    pub fn verify(&self) -> Result<(), ProtoError> {
        if Foreground::current(&self.root).as_ref() != Some(&self.target)
            || self.unread.load(Ordering::Acquire) != 0
            || self.sequence.load(Ordering::Acquire) != self.captured
        {
            return Err(rejected());
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Observations {
    pub unread: Arc<std::sync::atomic::AtomicUsize>,
    pub sequence: Arc<AtomicU64>,
    pub turn: Option<Turn>,
    pub detector_seen: bool,
    pub consumed: bool,
    revision: u64,
    job_working: bool,
}

pub(super) struct Turn {
    pub id: Uuid,
    pub generation: Uuid,
    pub state: ObservedTurn,
    pub working: bool,
    pub program: bool,
}

impl Observations {
    pub fn advance(&self) {
        self.sequence.fetch_add(1, Ordering::AcqRel);
    }

    pub fn program(&mut self, status: daedalus_proto::ProgramStatus, overridden: bool) -> bool {
        if status.revision <= self.revision {
            return false;
        }
        self.revision = status.revision;
        if overridden {
            self.job_working = false;
            return false;
        }
        self.consumed = false;
        if let Some(turn) = &mut self.turn {
            if !turn.program {
                turn.working = false;
            }
            turn.program = true;
            turn.note(status.state);
        }
        let complete =
            self.job_working && matches!(status.state, ProgramState::Idle | ProgramState::Done);
        self.job_working = status.state == ProgramState::Working;
        complete
    }

    pub fn agent(&mut self, state: AgentState) {
        self.advance();
        self.detector_seen = true;
        if !self.turn.as_ref().is_some_and(|t| t.program) {
            self.consumed = false;
        }
        if let Some(turn) = &mut self.turn
            && !turn.program
        {
            turn.note(match state {
                AgentState::Thinking => ProgramState::Working,
                AgentState::Idle => ProgramState::Idle,
                _ => ProgramState::Blocked,
            });
        }
    }

    pub fn interrupt(&mut self) {
        self.advance();
        if let Some(turn) = &mut self.turn
            && turn.state == ObservedTurn::Pending
        {
            turn.state = ObservedTurn::Replaced;
        }
    }
}

impl Turn {
    fn note(&mut self, state: ProgramState) {
        if self.state != ObservedTurn::Pending {
            return;
        }
        match state {
            ProgramState::Working => self.working = true,
            ProgramState::Idle | ProgramState::Done if self.working => {
                self.state = ObservedTurn::Complete
            }
            ProgramState::Blocked | ProgramState::Error => self.state = ObservedTurn::Blocked,
            _ => {}
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    any(target_os = "linux", target_os = "macos", windows),
    derive(serde::Serialize, serde::Deserialize)
)]
pub(super) enum Dispatch {
    #[cfg_attr(
        windows,
        allow(
            dead_code,
            reason = "Windows launches through a dedicated pipe and never constructs a terminal start"
        )
    )]
    Start {
        command: String,
        preset: Option<String>,
        executable: String,
    },
    Prompt {
        text: String,
        readiness: Option<ProgramReadiness>,
        submit: Option<SubmitKey>,
    },
    Submit(SubmitKey),
    Stop(Vec<u8>),
    Observe {
        expected: AgentState,
        text: String,
        keys: Vec<String>,
        turn: Uuid,
    },
}

impl PaneHandle {
    async fn dispatch(
        &self,
        generation: Option<Uuid>,
        request: Dispatch,
    ) -> Result<(), ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Dispatch {
                generation,
                request,
                reply,
            })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub(crate) async fn launch_generation(&self) -> Result<Uuid, ProtoError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::Generation { reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    #[cfg(unix)]
    pub(crate) async fn shell_start(
        &self,
        command: String,
        preset: Option<String>,
        executable: String,
    ) -> Result<Uuid, ProtoError> {
        let id = Uuid::new_v4();
        self.dispatch(
            Some(id),
            Dispatch::Start {
                command,
                preset,
                executable,
            },
        )
        .await?;
        Ok(id)
    }

    #[cfg(windows)]
    pub(crate) async fn connect_codex(&self, generation: Uuid) -> Result<(), ProtoError> {
        let root = self.monitor_root().ok_or_else(rejected)?;
        self.codex_link
            .as_ref()
            .ok_or_else(rejected)?
            .start(&root, generation)
            .await
    }

    pub(crate) async fn shell_generation(&self, generation: Uuid) -> Result<bool, ProtoError> {
        #[cfg(windows)]
        if self
            .codex_link
            .as_ref()
            .is_some_and(|link| link.live(generation))
            && self.monitor_root().is_some_and(|root| root.is_current())
        {
            return Ok(true);
        }
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::ShellGeneration { generation, reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub(crate) async fn send_observed(
        &self,
        expected: AgentState,
        text: String,
        keys: Vec<String>,
        generation: Option<Uuid>,
    ) -> Result<Uuid, ProtoError> {
        let turn = Uuid::new_v4();
        let text = if text.len() <= 65536 {
            text.replace("{{turn_id}}", &turn.to_string())
        } else {
            text
        };
        #[cfg(windows)]
        if let Some(id) = generation {
            self.codex_link
                .as_ref()
                .ok_or_else(rejected)?
                .send(id, turn, expected, text, &keys)
                .await?;
            return Ok(turn);
        }
        self.dispatch(
            generation,
            Dispatch::Observe {
                expected,
                text,
                keys,
                turn,
            },
        )
        .await?;
        Ok(turn)
    }

    pub(crate) async fn observed_turn(&self, turn: Uuid) -> Result<ObservedTurn, ProtoError> {
        #[cfg(windows)]
        {
            let state = self
                .codex_link
                .as_ref()
                .map_or(ObservedTurn::Replaced, |link| link.observed(turn));
            if state != ObservedTurn::Replaced {
                return Ok(state);
            }
        }
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(PaneCmd::ObservedTurn { turn, reply })
            .await
            .map_err(|_| ProtoError::PaneNotFound(self.id))?;
        rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?
    }

    pub(crate) async fn launch_write(
        &self,
        generation: Uuid,
        data: Vec<u8>,
        submitted: bool,
    ) -> Result<(), ProtoError> {
        if !submitted || !matches!(data.as_slice(), [3] | [27]) {
            return Err(ProtoError::InvalidRequest("Invalid stop key.".into()));
        }
        self.dispatch(Some(generation), Dispatch::Stop(data)).await
    }

    pub(crate) async fn launch_prompt(
        &self,
        generation: Uuid,
        text: String,
        readiness: Option<ProgramReadiness>,
        submit_key: SubmitKey,
    ) -> Result<(), ProtoError> {
        self.dispatch(
            Some(generation),
            Dispatch::Prompt {
                text,
                readiness,
                submit: Some(submit_key),
            },
        )
        .await
    }

    pub(crate) async fn launch_paste(
        &self,
        generation: Uuid,
        text: String,
        readiness: Option<ProgramReadiness>,
    ) -> Result<(), ProtoError> {
        self.dispatch(
            Some(generation),
            Dispatch::Prompt {
                text,
                readiness,
                submit: None,
            },
        )
        .await
    }

    pub(crate) async fn launch_submit(
        &self,
        generation: Uuid,
        key: SubmitKey,
    ) -> Result<(), ProtoError> {
        // PTY output can trail the writer acknowledgement under load. Wait for
        // the actor to consume the echo, then submit once with all guards intact.
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                tokio::time::sleep(Duration::from_millis(5)).await;
                let (reply, rx) = oneshot::channel();
                self.cmd_tx
                    .send(PaneCmd::WaitingForPasteEcho { reply })
                    .await
                    .map_err(|_| ProtoError::PaneNotFound(self.id))?;
                if !rx.await.map_err(|_| ProtoError::PaneNotFound(self.id))?? {
                    return Ok::<(), ProtoError>(());
                }
            }
        })
        .await
        .map_err(|_| rejected())??;
        self.dispatch(Some(generation), Dispatch::Submit(key)).await
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::shell_integration::ShellLaunchSpec;
    use crate::supervisor::{IsolationMode, Supervisor};
    use std::collections::HashMap;
    use tokio::time::{sleep, timeout};

    #[test]
    fn template_ready_once_waits_for_child_exec() {
        let mut sample = Foreground {
            pid: std::process::id() + 1,
            start: 1,
            #[cfg(target_os = "linux")]
            stack: 1,
            image: std::env::current_exe().unwrap(),
        };
        assert!(!sample.started());
        sample.image = "/bin/sh".into();
        assert!(sample.started());
    }

    async fn program(script: &str) -> PaneHandle {
        let workspace = WorkspaceId::new();
        let id = PaneId::new();
        let mut spawned = Supervisor::with_mode(IsolationMode::PgidFallback)
            .spawn_pty(
                workspace,
                id,
                PaneRole::Agent,
                std::path::Path::new("/"),
                80,
                10,
                &ShellLaunchSpec {
                    direct: true,
                    program: "/bin/sh".into(),
                    args: vec!["-c".into(), format!("printf R; {script}")],
                    extra_env: HashMap::new(),
                },
                &HashMap::new(),
            )
            .unwrap();
        // Bind the actor to the interpreter running the fixture, after any
        // shell launcher has finished exec. Keep all status markers on the PTY.
        let mut ready = [0];
        spawned.reader.read_exact(&mut ready).unwrap();
        assert_eq!(ready, *b"R");
        let pane = PaneHandle::spawn(
            workspace,
            id,
            PaneRole::Agent,
            80,
            10,
            spawned,
            broadcast::channel(16).0,
        );
        timeout(Duration::from_secs(3), async {
            while pane.summary().await.unwrap().program_status.is_none() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        pane
    }

    #[tokio::test]
    async fn send_observed_turn_writer_rechecks_foreground_and_output() {
        let pane =
            program(r"stty -echo; printf '\033]7501;state=idle\007'; read x; exec /bin/cat").await;
        let root = pane.monitor_root().unwrap();
        let target = Foreground::current(&root).unwrap();
        let observations = Observations::default();
        for change in ["unread", "sequence", "replacement"] {
            let proof = Proof {
                root: root.clone(),
                target: target.clone(),
                unread: observations.unread.clone(),
                sequence: observations.sequence.clone(),
                captured: observations.sequence.load(Ordering::Acquire),
            };
            proof.verify().unwrap();
            let (accepted, decision) = oneshot::channel();
            let (reply, result) = oneshot::channel();
            let (tx, mut rx) = mpsc::channel(1);
            tx.try_send(WriteRequest {
                proof: Some((proof, accepted)),
                data: b"task\r".to_vec(),
                reply,
                written: None,
            })
            .unwrap();

            // Hold the queue until the selected foreground or its state changes.
            match change {
                "unread" => observations.unread.store(1, Ordering::Release),
                "sequence" => observations.advance(),
                _ => {
                    pane.send_input(b"replace\r".to_vec()).await.unwrap();
                    timeout(Duration::from_secs(3), async {
                        while !Foreground::current(&root).is_some_and(|p| p.image.ends_with("cat"))
                        {
                            sleep(Duration::from_millis(5)).await;
                        }
                    })
                    .await
                    .unwrap();
                    assert!(root.is_current());
                }
            }
            let request = rx.recv().await.unwrap();
            let (proof, _) = request.proof.as_ref().unwrap();
            assert!(proof.verify().is_err());
            let mut successor_bytes = Vec::new();
            request.write_to(&mut successor_bytes);
            assert!(successor_bytes.is_empty());
            assert!(decision.await.is_err());
            assert_eq!(result.await.unwrap(), Err(rejected()));
            observations.unread.store(0, Ordering::Release);
        }
        pane.close().await;
    }

    #[tokio::test]
    async fn send_observed_turn_retains_rapid_completion_separately_from_ack() {
        let pane = program(r#"stty -echo; printf '\033]7501;state=idle\007'; read x; printf '%s' "$x"; printf '\033]7501;state=working\007\033]7501;state=idle\007'; read y; :"#).await;
        assert!(
            pane.send_observed(AgentState::Thinking, "wrong".into(), vec![], None)
                .await
                .is_err()
        );
        let turn = pane
            .send_observed(AgentState::Idle, "{{turn_id}}".into(), vec![], None)
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while pane.observed_turn(turn).await.unwrap() == ObservedTurn::Pending {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            pane.observed_turn(turn).await.unwrap(),
            ObservedTurn::Complete
        );
        assert!(
            !pane
                .search(turn.to_string(), true)
                .await
                .unwrap()
                .1
                .is_empty()
        );
        assert!(!pane.agent_turn(turn, false).await.unwrap());
        assert!(pane.agent_turn(turn, true).await.unwrap());
        pane.close().await;
    }

    #[tokio::test]
    async fn send_observed_turn_ignores_duplicate_idle_and_rejects_a_draft() {
        let pane = program(r#"stty -echo; printf '\033]7501;state=idle\007'; read x; printf '\033]7501;state=idle\007ack'; read y; :"#).await;
        let turn = pane
            .send_observed(AgentState::Idle, "task".into(), vec![], None)
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while pane.search("ack".into(), true).await.unwrap().1.is_empty() {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            pane.observed_turn(turn).await.unwrap(),
            ObservedTurn::Pending
        );
        pane.send_input(b"draft".to_vec()).await.unwrap();
        assert_eq!(
            pane.observed_turn(turn).await.unwrap(),
            ObservedTurn::Replaced
        );
        assert!(
            pane.send_observed(AgentState::Idle, "task".into(), vec![], None)
                .await
                .is_err()
        );
        pane.close().await;
    }

    #[tokio::test]
    async fn send_observed_turn_working_can_block_and_a_later_idle_does_not_clear_it() {
        let pane = program(r"stty -echo; printf '\033]7501;state=working\007'; read x; printf '\033]7501;state=blocked:kind=permission\007\033]7501;state=idle\007'; read y; :").await;
        assert!(
            pane.send_observed(AgentState::Idle, "wrong".into(), vec![], None)
                .await
                .is_err()
        );
        let turn = pane
            .send_observed(AgentState::Thinking, "task".into(), vec![], None)
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while pane.observed_turn(turn).await.unwrap() == ObservedTurn::Pending {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            pane.observed_turn(turn).await.unwrap(),
            ObservedTurn::Blocked
        );
        pane.close().await;
    }

    #[tokio::test]
    async fn send_observed_turn_does_not_count_override_or_a_replacement_program() {
        let pane =
            program(r"stty -echo; printf '\033]7501;state=idle\007'; read x; exec /bin/cat").await;
        let turn = pane
            .send_observed(AgentState::Idle, "task".into(), vec![], None)
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while pane.observed_turn(turn).await.unwrap() == ObservedTurn::Pending {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            pane.observed_turn(turn).await.unwrap(),
            ObservedTurn::Replaced
        );
        pane.close().await;
        let pane = program(r"stty -echo; printf '\033]7501;state=working\007'; read x; :").await;
        pane.set_agent_state_tracked(AgentState::Idle)
            .await
            .unwrap();
        assert!(
            pane.send_observed(AgentState::Idle, "task".into(), vec![], None)
                .await
                .is_err()
        );
        pane.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_ready_once_preserves_the_draft_when_canonical_input_would_truncate() {
        let pane = program(
            r#"
            stty icanon -echo
            printf '\033]7501;state=idle\007'
            IFS= read -r line
            case "$line" in y*z) printf 'received-%s' "${#line}" ;; esac
            read again
            :
        "#,
        )
        .await;
        let generation = pane.launch_generation().await.unwrap();
        let readiness = Some(ProgramReadiness::Status);
        let error = pane
            .launch_paste(generation, "é".repeat(2048), readiness)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("canonical input limit"));
        assert!(
            pane.launch_submit(generation, SubmitKey::Enter)
                .await
                .is_err()
        );
        assert!(
            pane.launch_prompt(generation, "x".repeat(5000), readiness, SubmitKey::Enter)
                .await
                .is_err()
        );

        // Rejected writes must leave the entire input buffer and guard untouched.
        let line = format!("y{}z", "x".repeat(4093));
        pane.launch_prompt(generation, line, readiness, SubmitKey::Enter)
            .await
            .unwrap();
        timeout(Duration::from_secs(3), async {
            while pane
                .search("received-4095".into(), true)
                .await
                .unwrap()
                .1
                .is_empty()
            {
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        pane.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_ready_once_ignores_only_the_echo_of_the_pending_paste() {
        for size in [32, 5000] {
            let pane=program(r#"stty -icanon echo; printf '\033]7501;state=idle\007'; IFS= read -r line; printf 'received-%s' "${#line}"; read again; :"#).await;
            let generation = pane.launch_generation().await.unwrap();
            let text = format!("{} Do not approve.", "x".repeat(size));
            pane.launch_paste(generation, text.clone(), Some(ProgramReadiness::Status))
                .await
                .unwrap();
            // The complete echo must still be visible on screen.
            timeout(Duration::from_secs(3), async {
                while pane
                    .search("approve.".into(), true)
                    .await
                    .unwrap()
                    .1
                    .is_empty()
                {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            pane.launch_submit(generation, SubmitKey::Enter)
                .await
                .unwrap();
            timeout(Duration::from_secs(3), async {
                while pane
                    .search(format!("received-{}", text.len()), true)
                    .await
                    .unwrap()
                    .1
                    .is_empty()
                {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            pane.close().await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_ready_once_refuses_a_real_prompt_after_the_paste() {
        for mode in ["echo", "-echo"] {
            let pane=program(&format!(r"stty -icanon {mode}; printf '\033]7501;state=idle\007'; dd bs=1 count=1 of=/dev/null 2>/dev/null; printf 'Do not approve.'; read again; :")).await;
            let generation = pane.launch_generation().await.unwrap();
            pane.launch_paste(
                generation,
                "Do not approve.".into(),
                Some(ProgramReadiness::Status),
            )
            .await
            .unwrap();
            timeout(Duration::from_secs(3), async {
                while pane.summary().await.unwrap().agent_state
                    != Some(AgentState::WaitingForApproval)
                {
                    sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert!(
                pane.launch_submit(generation, SubmitKey::Enter)
                    .await
                    .is_err()
            );
            pane.close().await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_ready_once_rejects_replacement_during_paste_delay() {
        let pane=program(r"stty raw -echo; printf '\033]7501;state=idle\007'; dd bs=1 count=1 of=/dev/null 2>/dev/null; exec /bin/cat").await;
        let generation = pane.launch_generation().await.unwrap();
        pane.launch_paste(generation, "x".into(), Some(ProgramReadiness::Status))
            .await
            .unwrap();
        sleep(Duration::from_millis(500)).await;
        assert!(
            pane.launch_submit(generation, SubmitKey::Enter)
                .await
                .is_err()
        );
        assert!(pane.launch_write(generation, vec![3], true).await.is_err());
        pane.close().await;
    }
}
