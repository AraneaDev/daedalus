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
