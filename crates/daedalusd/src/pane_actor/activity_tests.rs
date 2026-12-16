use super::*;
#[cfg(unix)]
use crate::shell_integration::ShellLaunchSpec;
#[cfg(unix)]
use crate::supervisor::{IsolationMode, Supervisor};
#[cfg(unix)]
use std::collections::HashMap;

/// A real PTY running `cat`, which echoes whatever it is given back as output.
#[cfg(unix)]
fn cat_pane() -> (PaneHandle, tempfile::TempDir) {
    let dir = tempfile::TempDir::new().unwrap();
    let (workspace, pane) = (WorkspaceId::new(), PaneId::new());
    let mut spawned = Supervisor::with_mode(IsolationMode::PgidFallback)
        .spawn_pty(
            workspace,
            pane,
            PaneRole::Agent,
            dir.path(),
            80,
            24,
            &ShellLaunchSpec {
                direct: true,
                program: "/bin/cat".into(),
                args: vec![],
                extra_env: HashMap::new(),
            },
            &HashMap::new(),
        )
        .unwrap();
    // Discard the shell launch tag to simulate an agent using this echo fixture.
    spawned.launch_preset = Some("codex".into());
    let (events, _) = broadcast::channel(16);
    let handle = PaneHandle::spawn(workspace, pane, PaneRole::Agent, 80, 24, spawned, events);
    (handle, dir)
}

#[cfg(unix)]
#[tokio::test]
async fn client_input_moves_last_input_but_an_unattended_paste_does_not() {
    let (pane, _dir) = cat_pane();
    assert_eq!(pane.activity().await.unwrap().last_input, None);

    pane.send_input(b"x".to_vec()).await.unwrap();
    let after_input = pane.activity().await.unwrap().last_input;
    assert!(after_input.is_some());

    // An earlier idle view is stale by the time the prompt is dispatched.
    pane.set_agent_state_tracked(AgentState::Idle)
        .await
        .unwrap();
    assert!(pane.guarded_prompt("nudge".into()).await.is_err());
    assert_eq!(pane.activity().await.unwrap().last_input, after_input);

    pane.paste(b"typed".to_vec()).await.unwrap();
    let after_paste = pane.activity().await.unwrap().last_input;
    assert!(after_paste > after_input);

    pane.paste_and_submit(b"action".to_vec()).await.unwrap();
    assert!(pane.activity().await.unwrap().last_input > after_paste);
    pane.close().await;
}

#[cfg(unix)]
#[tokio::test]
async fn an_unattended_paste_still_reaches_the_pane_as_output() {
    let (pane, _dir) = cat_pane();
    // A silent cat gives no output to signal that exec has finished.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let root = pane.monitor_root().unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !dispatch::Foreground::current(&root)
                .is_some_and(|p| Some(p.pid) == root.live_pid() && p.matches_program("/bin/cat"))
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cat did not become the foreground program");
    }
    assert_eq!(pane.activity().await.unwrap().last_output, None);
    assert!(
        pane.guarded_input(AgentState::Idle, "task".into(), vec![], true)
            .await
            .is_err()
    );
    let turn = pane.guarded_prompt("nudge".into()).await.unwrap();
    assert!(!pane.agent_turn(turn, false).await.unwrap());
    assert!(pane.agent_turn(Uuid::new_v4(), true).await.is_err());
    assert!(pane.agent_turn(turn, true).await.unwrap());
    assert!(pane.agent_turn(turn, false).await.unwrap());
    let mut activity = pane.activity().await.unwrap();
    for _ in 0..200 {
        if activity.last_output.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        activity = pane.activity().await.unwrap();
    }
    assert!(activity.last_output.is_some());
    assert!(activity.last_output_wall_ms.is_some());
    assert_eq!(activity.last_input, None);
    pane.close().await;
}

#[test]
fn output_moves_last_output_and_the_wall_clock_at_most_every_five_seconds() {
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Agent,
        80,
        24,
        EventPublisher::new(broadcast::channel(1).0),
        Default::default(),
    );
    let start = Instant::now();
    let wall = 1_700_000_000_000;
    assert_eq!(
        (output.last_output, output.last_output_wall_ms),
        (None, None)
    );

    output.note_output(start, wall);
    assert_eq!(output.last_output_wall_ms, Some(wall));

    // Within the throttle window the Instant follows every chunk, the wall clock does not.
    let later = start + Duration::from_millis(4_999);
    output.note_output(later, wall + 4_999);
    assert_eq!(output.last_output, Some(later));
    assert_eq!(output.last_output_wall_ms, Some(wall));

    let later = start + Duration::from_millis(5_000);
    output.note_output(later, wall + 5_000);
    assert_eq!(output.last_output, Some(later));
    assert_eq!(output.last_output_wall_ms, Some(wall + 5_000));
}

#[tokio::test]
async fn activity_reports_the_last_non_blank_screen_line() {
    let (writer, _) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Agent,
        400,
        6,
        EventPublisher::new(broadcast::channel(1).0),
        Default::default(),
    );
    let wall = 1_700_000_000_000;
    // The throttle runs on the monotonic clock: `at(ms)` is that long after the start.
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    assert_eq!(output.last_line(at(0)), None);

    output.feed_at(b"a\r\nb  \r\n\r\n", &writer, at(0), wall);
    assert_eq!(output.last_line(at(0)).as_deref(), Some("b"));

    // Within the throttle window the line waits, then catches up when asked.
    output.feed_at(b"c\r\n", &writer, at(1_000), wall + 1_000);
    assert_eq!(output.last_line(at(4_999)).as_deref(), Some("b"));
    assert_eq!(output.last_line(at(5_000)).as_deref(), Some("c"));

    output.feed_at(&[b'x'; 300], &writer, at(10_000), wall + 10_000);
    let long = output.last_line(at(10_000)).unwrap();
    assert_eq!(long, "x".repeat(160));
}

#[tokio::test]
async fn a_wall_clock_step_back_does_not_hold_the_last_line() {
    let (writer, _) = mpsc::channel(1);
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Agent,
        80,
        6,
        EventPublisher::new(broadcast::channel(1).0),
        Default::default(),
    );
    let start = Instant::now();
    let wall = 1_700_000_000_000;
    output.feed_at(b"a\r\n", &writer, start, wall);
    // The wall clock is set back an hour while 6 s pass: the capture throttle runs on the
    // monotonic clock, so the new line is read at once.
    let later = start + Duration::from_secs(6);
    output.feed_at(b"b\r\n", &writer, later, wall - 3_600_000);
    assert_eq!(output.last_line(later).as_deref(), Some("b"));
}

#[test]
fn shell_agent_alias_expired_thinking_cannot_make_a_silent_provider_ready() {
    let mut output = PaneOutput::new(
        WorkspaceId::new(),
        PaneId::new(),
        PaneRole::Agent,
        80,
        6,
        EventPublisher::new(broadcast::channel(1).0),
        Default::default(),
    );
    let now = Instant::now();
    let detector = output.detector.as_mut().unwrap();
    detector.configure(&["codex".into()]);
    detector.set_override(AgentState::Thinking, now, Duration::from_secs(30));
    output.tick_agent(now + Duration::from_secs(31));
    assert_eq!(output.detector.as_ref().unwrap().state(), AgentState::Idle);
    assert!(!output.observations.detector_seen);
    output.tick_agent(now + Duration::from_secs(32));
    assert!(!output.observations.detector_seen);
    let (writer, _) = mpsc::channel(1);
    output.feed_at(b"working", &writer, now + Duration::from_secs(33), 1);
    assert!(output.observations.detector_seen);
    output.tick_agent(now + Duration::from_secs(60));
    assert_eq!(output.detector.as_ref().unwrap().state(), AgentState::Idle);
}
