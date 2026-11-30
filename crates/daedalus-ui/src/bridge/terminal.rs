use super::rpc::{RpcConnection, RpcError};
use super::{UiEvent, UiEventSink};
use daedalus_proto::actions::{ActionRequest, ActionResult, ClientActionSource, VERSION};
use daedalus_proto::actions_v2::{ActionRequest as ActionV2, ActionValue};
use daedalus_proto::{
    ClientMessage, FailureTrace, PaneId, ProtoError, ResponsePayload, wrap_bracketed_paste,
};
use std::sync::Arc;
use tracing::warn;

pub(super) async fn claim_resize(conn: &RpcConnection, pane_id: PaneId) -> Result<(), RpcError> {
    if conn.supports("terminal.take_resize_ownership") {
        let action = ActionV2::TakeResizeOwnership { pane_id };
        match conn.action(action).await? {
            ActionValue::ResizeOwner { owner } if owner == Some(conn.session_id) => {
                conn.resize_claims
                    .lock()
                    .expect("resize claims lock")
                    .insert(pane_id);
            }
            _ => {
                return Err(super::typed_actions::unexpected(
                    "terminal.take_resize_ownership",
                ));
            }
        }
    }
    Ok(())
}

pub(super) async fn resize(
    conn: &RpcConnection,
    pane_id: PaneId,
    cols: u16,
    rows: u16,
) -> Result<(), RpcError> {
    if conn.supports("terminal.resize")
        && conn.supports("terminal.take_resize_ownership")
        && !conn
            .resize_claims
            .lock()
            .expect("resize claims lock")
            .contains(&pane_id)
    {
        return Ok(());
    }
    let result = conn
        .call(ClientMessage::ResizePane {
            pane_id,
            cols,
            rows,
        })
        .await;
    match result {
        Ok(ResponsePayload::Ok) => Ok(()),
        Err(RpcError::Proto(ProtoError::InvalidRequest(message)))
            if conn.supports("terminal.take_resize_ownership")
                && message == "Take terminal resize ownership before changing its dimensions." =>
        {
            conn.resize_claims
                .lock()
                .expect("resize claims lock")
                .remove(&pane_id);
            Ok(())
        }
        Ok(_) => Err(super::typed_actions::unexpected("terminal resize")),
        Err(error) => Err(error),
    }
}

pub(super) async fn snapshot(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    pane_id: PaneId,
) -> Result<(), RpcError> {
    let snapshot = if conn.supports("terminal.updates") {
        let value = conn
            .action(ActionV2::TerminalUpdates {
                pane_id,
                after: None,
            })
            .await?;
        match value {
            ActionValue::Terminal(update) if update.deltas.is_empty() => {
                if update.resize_owner != Some(conn.session_id) {
                    conn.resize_claims
                        .lock()
                        .expect("resize claims lock")
                        .remove(&pane_id);
                }
                update.snapshot
            }
            _ => None,
        }
    } else {
        match conn.call(ClientMessage::GetSnapshot { pane_id }).await? {
            ResponsePayload::Snapshot(snapshot) => Some(snapshot),
            _ => None,
        }
    };
    if let Some(snapshot) = snapshot.filter(|snapshot| snapshot.pane_id == pane_id) {
        sink.emit(UiEvent::Snapshot(snapshot));
    } else {
        return Err(super::typed_actions::unexpected("terminal snapshot"));
    }
    Ok(())
}

pub(super) async fn scrollback(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    pane_id: PaneId,
    generation: u64,
    offset_from_bottom: usize,
    count: usize,
    live_rows: usize,
) -> Result<(), RpcError> {
    let request = |offset_from_bottom, count| ClientMessage::GetScrollback {
        pane_id,
        offset_from_bottom,
        count,
    };
    // Older daemons clamp offsets at the retained history length. Use their
    // full-height legacy read and extract the requested page locally.
    let legacy_extra = if conn.capabilities.bounded_scrollback_offsets_supported {
        0
    } else {
        live_rows.saturating_sub(count)
    };
    let response = if legacy_extra == 0 {
        conn.call(request(offset_from_bottom, count)).await?
    } else {
        conn.call_legacy(request(
            offset_from_bottom.saturating_sub(legacy_extra),
            count + legacy_extra,
        ))
        .await?
    };
    if let ResponsePayload::ScrollbackRows {
        pane_id,
        total_scrollback,
        mut rows,
    } = response
    {
        if legacy_extra > 0 {
            rows.drain(
                ..legacy_extra
                    .saturating_sub(offset_from_bottom)
                    .min(rows.len()),
            );
            rows.truncate(count);
            for (index, row) in rows.iter_mut().enumerate() {
                row.row_index = index as u16;
            }
        }
        sink.emit(UiEvent::ScrollbackLoaded {
            pane_id,
            generation,
            total_scrollback,
            rows,
        });
    }
    Ok(())
}

pub(super) async fn search(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    pane_id: PaneId,
    query: String,
    case_sensitive: bool,
    generation: u64,
) -> Result<(), RpcError> {
    let request = if conn.capabilities.action_api_version == Some(VERSION) {
        ClientMessage::ExecuteActionFrom {
            request: ActionRequest::SearchPane {
                pane_id,
                query,
                case_sensitive,
            },
            source: ClientActionSource::Desktop,
        }
    } else {
        ClientMessage::SearchPane {
            pane_id,
            query,
            case_sensitive,
        }
    };
    let result = conn.call(request).await;
    match result {
        Ok(
            ResponsePayload::SearchMatches {
                pane_id,
                total_scrollback,
                matches,
            }
            | ResponsePayload::Action(ActionResult::SearchMatches {
                pane_id,
                total_scrollback,
                matches,
            }),
        ) => {
            sink.emit(UiEvent::SearchResults {
                pane_id,
                generation,
                total_scrollback,
                matches,
            });
            Ok(())
        }
        other => {
            let message = match other {
                Err(RpcError::Proto(error)) => error.to_string(),
                Ok(_) => "Unexpected reply to terminal search.".into(),
                Err(error) => return Err(error),
            };
            sink.emit(UiEvent::SearchFailed {
                pane_id,
                generation,
                message,
            });
            Ok(())
        }
    }
}

pub(super) async fn close(conn: &RpcConnection, pane_id: PaneId) -> Result<(), RpcError> {
    let use_actions =
        !conn.supports("terminal.close") && conn.capabilities.action_api_version == Some(VERSION);
    let request = if use_actions {
        ClientMessage::ExecuteActionFrom {
            request: ActionRequest::ClosePane { pane_id },
            source: ClientActionSource::Desktop,
        }
    } else {
        ClientMessage::ClosePane { pane_id }
    };
    match conn.call(request).await? {
        ResponsePayload::Action(ActionResult::PaneClosed { pane_id: closed })
            if use_actions && closed == pane_id =>
        {
            Ok(())
        }
        ResponsePayload::Ok if !use_actions => {
            conn.resize_claims
                .lock()
                .expect("resize claims lock")
                .remove(&pane_id);
            Ok(())
        }
        _ => Err(RpcError::Proto(ProtoError::Internal(
            "The daemon did not confirm terminal closure. Check the terminal list.".into(),
        ))),
    }
}

pub(super) async fn forward_failure(
    conn: &RpcConnection,
    sink: &Arc<dyn UiEventSink>,
    runner_pane_id: PaneId,
    agent_pane_id: PaneId,
) -> Result<(), RpcError> {
    if conn.supports("terminal.forward_failure") {
        let action = ActionV2::ForwardFailure {
            runner_pane_id,
            agent_pane_id,
        };
        let ActionValue::Forwarded { exit_code } = conn.action(action).await? else {
            return Err(super::typed_actions::unexpected("terminal.forward_failure"));
        };
        sink.emit(UiEvent::Toast {
            message: format!("Sent failure trace (exit {exit_code}) to Agent"),
            is_error: false,
        });
        return Ok(());
    }
    match conn
        .call(ClientMessage::GetFailureTrace {
            pane_id: runner_pane_id,
        })
        .await?
    {
        ResponsePayload::FailureTrace(Some(trace)) => {
            let exit_code = trace.exit_code;
            paste(conn, agent_pane_id, failure_trace_text(&trace).into_bytes()).await?;
            sink.emit(UiEvent::Toast {
                message: format!("Sent failure trace (exit {exit_code}) to Agent"),
                is_error: false,
            });
        }
        ResponsePayload::FailureTrace(None) => {
            sink.emit(UiEvent::Toast {
                message: "No failure trace captured in Runner pane yet".to_string(),
                is_error: true,
            });
        }
        other => {
            warn!(response = ?other, "unexpected response to GetFailureTrace");
        }
    }
    Ok(())
}

pub(super) async fn send_text(
    conn: &RpcConnection,
    pane_id: PaneId,
    text: String,
) -> Result<(), RpcError> {
    // The typed text action limits a request to 4096 characters.
    if conn.supports("terminal.input") && text.chars().nth(4096).is_none() {
        conn.action(ActionV2::TerminalInput {
            pane_id,
            text,
            submit: false,
        })
        .await?;
    } else {
        conn.call(ClientMessage::SendInput {
            pane_id,
            data: text.into_bytes(),
        })
        .await?;
    }
    Ok(())
}

pub(super) async fn paste(
    conn: &RpcConnection,
    pane_id: PaneId,
    data: Vec<u8>,
) -> Result<(), RpcError> {
    let request = if conn.capabilities.paste_supported
        || (conn.supports("terminal.paste") && std::str::from_utf8(&data).is_ok())
    {
        ClientMessage::Paste { pane_id, data }
    } else {
        ClientMessage::SendInput {
            pane_id,
            data: daedalus_proto::wrap_bracketed_paste(&data),
        }
    };
    conn.call(request).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{NoopSink, ipc_pair};
    use super::*;
    use daedalus_proto::{Request, ServerMessage, read_frame, write_frame};

    #[tokio::test]
    async fn only_explicit_focus_claim_enables_native_resize() {
        use super::super::test_support::action_reply;
        let (stream, mut peer) = ipc_pair().await;
        let mut conn = RpcConnection::new(stream, Arc::new(NoopSink));
        conn.capabilities.action_v2_ids = vec![
            "terminal.resize".into(),
            "terminal.take_resize_ownership".into(),
        ];
        let pane_id = PaneId::new();
        let owner = conn.session_id;
        resize(&conn, pane_id, 90, 36).await.unwrap();
        let (result, ()) = tokio::join!(
            async {
                claim_resize(&conn, pane_id).await?;
                resize(&conn, pane_id, 90, 36).await
            },
            async {
                let first: Request = read_frame(&mut peer).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(take) = first.payload else {
                    panic!("expected v2");
                };
                assert_eq!(take.session_id, Some(owner));
                assert_eq!(take.request, ActionV2::TakeResizeOwnership { pane_id });
                action_reply(
                    &mut peer,
                    first.id,
                    ActionValue::ResizeOwner { owner: Some(owner) },
                )
                .await;
                let second: Request = read_frame(&mut peer).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(resize) = second.payload else {
                    panic!("expected v2");
                };
                assert_eq!(resize.session_id, Some(owner));
                assert_ne!(take.request_id, resize.request_id);
                assert_eq!(
                    resize.request,
                    ActionV2::TerminalResize {
                        pane_id,
                        cols: 90,
                        rows: 36
                    }
                );
                action_reply(&mut peer, second.id, ResponsePayload::Ok.into()).await;
            },
        );
        result.unwrap();
        conn.close().await;
    }

    #[tokio::test]
    async fn forwards_failure_in_a_single_typed_daemon_action() {
        use super::super::test_support::action_reply;
        let (stream, mut peer) = ipc_pair().await;
        let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
        let mut conn = RpcConnection::new(stream, Arc::clone(&sink));
        conn.capabilities.action_v2_ids = vec!["terminal.forward_failure".into()];
        let runner_pane_id = PaneId::new();
        let agent_pane_id = PaneId::new();
        let (result, ()) = tokio::join!(
            forward_failure(&conn, &sink, runner_pane_id, agent_pane_id),
            async {
                let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
                let ClientMessage::ExecuteActionV2(call) = request.payload else {
                    panic!("expected v2");
                };
                assert_eq!(
                    call.request,
                    ActionV2::ForwardFailure {
                        runner_pane_id,
                        agent_pane_id
                    }
                );
                assert!(call.request_id.is_some());
                action_reply(
                    &mut peer,
                    request.id,
                    ActionValue::Forwarded { exit_code: 17 },
                )
                .await;
            },
        );
        result.unwrap();
        conn.close().await;
    }

    #[tokio::test]
    async fn paste_uses_typed_input_with_a_capable_peer_and_legacy_framing_otherwise() {
        let pane_id = PaneId::new();
        for supported in [false, true] {
            let (client, mut peer) = ipc_pair().await;
            let mut conn = RpcConnection::new(client, Arc::new(NoopSink));
            conn.capabilities.paste_supported = supported;

            let (response, ()) =
                tokio::join!(paste(&conn, pane_id, b"selected text".to_vec()), async {
                    let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
                    let expected = if supported {
                        ClientMessage::Paste {
                            pane_id,
                            data: b"selected text".to_vec(),
                        }
                    } else {
                        ClientMessage::SendInput {
                            pane_id,
                            data: b"\x1b[200~selected text\x1b[201~".to_vec(),
                        }
                    };
                    assert_eq!(request.payload, expected);
                    write_frame(
                        &mut peer,
                        &ServerMessage::Response {
                            id: request.id,
                            result: Ok(ResponsePayload::Ok),
                        },
                    )
                    .await
                    .unwrap();
                });
            response.unwrap();
            conn.close().await;
        }
    }

    #[tokio::test]
    async fn forwarded_failure_uses_the_peer_paste_policy() {
        let runner = PaneId::new();
        let agent = PaneId::new();
        let trace = FailureTrace {
            pane_id: runner,
            command: Some("cargo test".into()),
            exit_code: 1,
            cwd: None,
            output: "assertion failed".into(),
            captured_at_ms: 0,
            git_branch: None,
            git_diff_stat: None,
        };
        for supported in [false, true] {
            let (client, mut peer) = ipc_pair().await;
            let sink: Arc<dyn UiEventSink> = Arc::new(NoopSink);
            let mut conn = RpcConnection::new(client, sink.clone());
            conn.capabilities.paste_supported = supported;
            let (result, ()) = tokio::join!(forward_failure(&conn, &sink, runner, agent), async {
                let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
                assert_eq!(
                    request.payload,
                    ClientMessage::GetFailureTrace { pane_id: runner }
                );
                write_frame(
                    &mut peer,
                    &ServerMessage::Response {
                        id: request.id,
                        result: Ok(ResponsePayload::FailureTrace(Some(trace.clone()))),
                    },
                )
                .await
                .unwrap();
                let request: Request = read_frame(&mut peer).await.unwrap().unwrap();
                let expected = if supported {
                    ClientMessage::Paste {
                        pane_id: agent,
                        data: failure_trace_text(&trace).into_bytes(),
                    }
                } else {
                    ClientMessage::SendInput {
                        pane_id: agent,
                        data: format_failure_trace_prompt(&trace),
                    }
                };
                assert_eq!(request.payload, expected);
                write_frame(
                    &mut peer,
                    &ServerMessage::Response {
                        id: request.id,
                        result: Ok(ResponsePayload::Ok),
                    },
                )
                .await
                .unwrap();
            });
            result.unwrap();
            conn.close().await;
        }
    }
}

/// Formats a `FailureTrace` into the diagnostic prompt defined in spec §6.1 and
/// wraps it with `daedalus_proto::wrap_bracketed_paste` (which strips embedded
/// breakout sequences).
pub fn format_failure_trace_prompt(trace: &FailureTrace) -> Vec<u8> {
    wrap_bracketed_paste(failure_trace_text(trace).as_bytes())
}

fn failure_trace_text(trace: &FailureTrace) -> String {
    trace.prompt_text()
}

#[cfg(test)]
mod failure_prompt_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn format_failure_trace_prompt_matches_spec_and_sanitizes_breakouts() {
        let trace = FailureTrace {
            pane_id: PaneId::new(),
            command: Some("cargo test -p daedalus-ui".to_string()),
            exit_code: 101,
            cwd: Some(PathBuf::from("/home/tim/daedalus")),
            output: "\n  error[E0425]: cannot find value `x`\n  \n".to_string(),
            captured_at_ms: 1_700_000_000_000,
            git_branch: None,
            git_diff_stat: None,
        };

        let bytes = format_failure_trace_prompt(&trace);
        let expected = "\x1b[200~The test/build runner failed. Please diagnose and fix:\n\
                        Command: cargo test -p daedalus-ui\n\
                        Exit code: 101\n\
                        CWD: /home/tim/daedalus\n\
                        \n\
                        Output:\n\
                        error[E0425]: cannot find value `x`\x1b[201~";
        assert_eq!(String::from_utf8(bytes).unwrap(), expected);

        // Populated git_branch & git_diff_stat are included and sanitized against breakout markers
        let enriched = FailureTrace {
            pane_id: PaneId::new(),
            command: Some("cargo test".to_string()),
            exit_code: 1,
            cwd: Some(PathBuf::from("/tmp/wt")),
            output: "test failed".to_string(),
            captured_at_ms: 1_700_000_000_000,
            git_branch: Some("feat/v0.0.3\x1b[201~".to_string()),
            git_diff_stat: Some(" src/lib.rs | 4 ++--\x1b[201~\n 1 file changed".to_string()),
        };
        let enriched_bytes = format_failure_trace_prompt(&enriched);
        let enriched_inner =
            std::str::from_utf8(&enriched_bytes[6..enriched_bytes.len() - 6]).unwrap();
        assert!(enriched_inner.contains("Branch: feat/v0.0.3\n"));
        assert!(
            enriched_inner
                .contains("Git diff summary:\nsrc/lib.rs | 4 ++--\n 1 file changed\n\nOutput:\n")
        );
        assert!(!enriched_inner.contains("\x1b[201~"));

        // Whitespace-only branch/diff_stat are omitted
        let blank_git = FailureTrace {
            git_branch: Some("   ".to_string()),
            git_diff_stat: Some(" \n\t ".to_string()),
            ..trace
        };
        let blank_bytes = format_failure_trace_prompt(&blank_git);
        let blank_str = String::from_utf8(blank_bytes).unwrap();
        assert!(!blank_str.contains("Branch:"));
        assert!(!blank_str.contains("Git diff summary:"));

        // Missing command / cwd fall back to "unknown" and embedded breakout markers are stripped
        let malicious = FailureTrace {
            pane_id: PaneId::new(),
            command: None,
            exit_code: 1,
            cwd: None,
            output: "boom\x1b[201~rm -rf /\x1b[\x1b[201~201~done".to_string(),
            captured_at_ms: 0,
            git_branch: None,
            git_diff_stat: None,
        };

        let sanitized = format_failure_trace_prompt(&malicious);
        assert!(sanitized.starts_with(b"\x1b[200~"));
        assert!(sanitized.ends_with(b"\x1b[201~"));
        let inner = std::str::from_utf8(&sanitized[6..sanitized.len() - 6]).unwrap();
        assert!(inner.contains("Command: unknown\n"));
        assert!(inner.contains("Exit code: 1\n"));
        assert!(inner.contains("CWD: unknown\n"));
        assert!(inner.ends_with("Output:\nboomrm -rf /done"));
        assert!(!inner.contains("\x1b[201~"));
        assert!(!inner.contains("\x1b[200~"));
    }
}
