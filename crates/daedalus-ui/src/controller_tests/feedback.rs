use super::*;
use daedalus_ui::state::feedback::{Control, DESTINATION};
use winit::keyboard::{KeyCode, PhysicalKey};

#[test]
fn feedback_draft_review() {
    let mut w = Workbench::new();
    let app = &mut w.app;
    let mut opened = Vec::new();
    app.captured_clipboard = Some(String::new());
    let malicious = "https://example.invalid/?redirect=file:///etc/passwd";
    assert!(!app.review_feedback("unknown", malicious));
    assert!(app.review_feedback("agent", malicious));
    assert!(
        app.state
            .feedback
            .as_ref()
            .unwrap()
            .title()
            .contains("agent")
    );
    assert!(!app.review_feedback("person", "replacement"));
    app.commit_text(" edited".into());
    app.key_pressed(
        PhysicalKey::Code(KeyCode::Escape),
        &Key::Named(NamedKey::Escape),
        None,
        false,
    );
    app.confirm_feedback(Control::Open, |url| {
        opened.push(url);
        Ok(())
    });
    assert!(app.state.feedback.is_none());
    assert_eq!(app.captured_clipboard.as_deref(), Some(""));
    assert!(opened.is_empty());

    assert!(app.review_feedback("person", "First"));
    assert!(
        !app.state
            .feedback
            .as_ref()
            .unwrap()
            .title()
            .contains("agent")
    );
    app.commit_text(format!("\n{malicious}"));
    app.confirm_feedback(Control::Copy, |_| panic!("copy must work offline"));
    assert_eq!(
        app.captured_clipboard.as_ref().unwrap(),
        &format!("First\n{malicious}")
    );
    app.confirm_feedback(Control::Open, |url| {
        opened.push(url);
        Err(std::io::ErrorKind::NetworkUnreachable.into())
    });
    assert!(app.state.feedback.as_ref().unwrap().notice.is_some());
    assert_eq!(opened, [DESTINATION]);
    opened.clear();
    app.commit_text(" reviewed".into());
    for _ in 0..2 {
        app.confirm_feedback(Control::Open, |url| {
            opened.push(url);
            Ok(())
        });
    }
    assert_eq!(opened, [DESTINATION]);
    assert_eq!(
        DESTINATION,
        "https://github.com/AraneaDev/daedalus/issues/new"
    );
    assert_eq!(
        app.captured_clipboard.as_ref().unwrap(),
        &format!("First\n{malicious} reviewed")
    );
    assert!(app.state.feedback.is_none());
}

#[test]
fn interactive_viewer_rechecks_deadline_preferences_and_unfinished_drafts() {
    use daedalus_proto::actions_v2::{
        ActionRequest,
        client_local::{Completion, Failure, Output, Prompt},
    };
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    use uuid::Uuid;

    let mut w = Workbench::new();
    let registration = Arc::new(());
    let deliver = |w: &mut Workbench, request, deadline| {
        let id = Uuid::new_v4();
        w.app.handle_daemon_event(UiEvent::ApplyPaneView {
            prompt: Box::new(Prompt {
                approval_id: id,
                requester: daedalus_proto::actions::ActionOrigin::HumanAuthenticated,
                request,
                expires_in_ms: 5000,
            }),
            deadline,
            registration: Arc::downgrade(&registration),
        });
        let UiCommand::FinishLocalAction {
            approval_id,
            outcome,
        } = w.command()
        else {
            panic!("missing completion");
        };
        assert_eq!(approval_id, id);
        outcome
    };
    let alert = ActionRequest::NotificationShow {
        event_id: "build".into(),
        title: "Build".into(),
        body: "Finished".into(),
        corner: Some("top-left".into()),
        sound: Some(false),
    };
    let draft = |text: &str| ActionRequest::FeedbackDraft {
        origin: "agent".into(),
        text: text.into(),
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    w.app.ui_config.alerts.desktop = Some(false);
    w.app.ui_config.alerts.delay_seconds = 30;
    assert_eq!(
        deliver(&mut w, alert.clone(), deadline),
        Completion::Failed(Failure::Unavailable)
    );
    w.app.ui_config.alerts.desktop = Some(true);
    assert_eq!(
        deliver(&mut w, alert, deadline),
        Completion::Completed(Output::Done)
    );
    assert_eq!(
        deliver(&mut w, draft("expired"), Instant::now()),
        Completion::Cancelled
    );
    assert!(w.app.state.feedback.is_none());
    assert_eq!(
        deliver(&mut w, draft("original"), deadline),
        Completion::Completed(Output::Done)
    );
    w.app.commit_text(" edited".into());
    assert_eq!(
        deliver(&mut w, draft("overwrite"), deadline),
        Completion::Failed(Failure::Unavailable)
    );
    w.app.captured_clipboard = Some(String::new());
    w.app
        .confirm_feedback(Control::Copy, |_| panic!("unexpected browser launch"));
    assert_eq!(w.app.captured_clipboard.as_deref(), Some("original edited"));
}
