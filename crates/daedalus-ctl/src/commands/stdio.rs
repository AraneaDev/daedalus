//! One JSON-RPC request or notification per line. Only the daemon executes actions.
use super::{common::supports_v2, rpc_actions};
use crate::client::{ClientError, DaemonClient};
use daedalus_proto::actions::error_code;
use daedalus_proto::actions_v2::{self, ActionCall, ActionKind, EventCursor, EventPage};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval};

const MAX_LINE: u64 = 2 * 1024 * 1024;

// A dedicated reader can be left blocked in an OS read when the daemon disconnects.
// Tokio's blocking pool would keep the process alive until stdin closed.
fn input() -> io::Result<mpsc::Receiver<io::Result<Vec<u8>>>> {
    let (tx, rx) = mpsc::channel(1);
    std::thread::Builder::new()
        .name("rpc-stdin".into())
        .spawn(move || {
            let mut reader = io::stdin().lock();
            loop {
                let mut line = Vec::new();
                let read = reader
                    .by_ref()
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line);
                match read {
                    Ok(0) => break,
                    Ok(_) if line.last() == Some(&b'\n') => {
                        line.pop();
                    }
                    Ok(_) if line.len() as u64 > MAX_LINE => {
                        // Drain through the delimiter before interpreting another request.
                        if let Err(err) = reader.skip_until(b'\n') {
                            let _ = tx.blocking_send(Err(err));
                            break;
                        }
                        line.clear();
                    }
                    Ok(_) => {}
                    Err(err) => {
                        let _ = tx.blocking_send(Err(err));
                        break;
                    }
                }
                if tx.blocking_send(Ok(line)).is_err() {
                    break;
                }
            }
        })?;
    Ok(rx)
}

fn send(value: Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &value)?;
    output.write_all(b"\n")?;
    output.flush()
}

pub(crate) async fn run(client: &mut DaemonClient) -> Result<(), ClientError> {
    let mut lines = input()?;
    let mut cursor = None;
    let mut poll = interval(Duration::from_millis(200));
    poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else {return Ok(())};
                if let Some(reply) = handle(client, &mut cursor, &line?).await? {
                    send(reply)?;
                }
            }
            _ = poll.tick(), if cursor.is_some() => {
                let page = events(client, cursor).await?;
                for event in page.events {
                    send(json!({"jsonrpc":"2.0","method":"daemon.event","params":{"event":event}}))?;
                }
                cursor = Some(page.cursor);
            }
        }
    }
}

async fn events(
    client: &mut DaemonClient,
    after: Option<EventCursor>,
) -> Result<EventPage, ClientError> {
    match client
        .request(ClientMessage::ReadActionEventsV2 { after })
        .await?
    {
        ResponsePayload::ActionEventsV2(page) if page.gap => {
            Err("Daemon event gap. Refresh state and subscribe again.".into())
        }
        ResponsePayload::ActionEventsV2(page) => Ok(page),
        _ => Err("Unexpected daemon event response.".into()),
    }
}

fn error(code: i32, message: &str) -> Value {
    json!({"code":code,"message":message})
}

async fn handle(
    client: &mut DaemonClient,
    cursor: &mut Option<EventCursor>,
    line: &[u8],
) -> Result<Option<Value>, ClientError> {
    let invalid = |code, message: &str| {
        Ok(Some(
            json!({"jsonrpc":"2.0","id":null,"error":error(code,message)}),
        ))
    };
    let request = match serde_json::from_slice(line) {
        Ok(Strict(Value::Object(request))) => request,
        Ok(_) => return invalid(-32600, "Invalid request"),
        Err(_) => return invalid(-32700, "Parse error"),
    };
    let Some(method) = request.get("method").and_then(Value::as_str) else {
        return invalid(-32600, "Invalid request");
    };
    let id = request.get("id");
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || id.is_some_and(|id| !(id.is_string() || id.is_i64() || id.is_u64() || id.is_null()))
        || request
            .keys()
            .any(|key| !matches!(key.as_str(), "jsonrpc" | "method" | "params" | "id"))
    {
        return invalid(-32600, "Invalid request");
    }
    let outcome = match dispatch(client, cursor, method, request.get("params")).await {
        Ok(outcome) => outcome,
        Err(err) => {
            let Some(proto) = err.downcast_ref::<ProtoError>() else {
                return Err(err);
            };
            Err(
                json!({"code":-32000,"message":"Daemon rejected request","data":{"code":error_code(proto)}}),
            )
        }
    };
    Ok(id.map(|id| match outcome {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
    }))
}

async fn dispatch(
    client: &mut DaemonClient,
    cursor: &mut Option<EventCursor>,
    method: &str,
    params: Option<&Value>,
) -> Result<Result<Value, Value>, ClientError> {
    let invalid = || Err(error(-32602, "Invalid params"));
    if matches!(
        method,
        "rpc.discover" | "daemon.subscribe" | "daemon.unsubscribe"
    ) && params.is_some_and(|params| !params.as_object().is_some_and(|obj| obj.is_empty()))
    {
        return Ok(invalid());
    }
    match method {
        "rpc.discover" => Ok(Ok(actions_v2::openrpc())),
        "daemon.subscribe" => {
            if cursor.is_none() {
                if !supports_v2(client, None).await? {
                    return Ok(Err(error(-32000, "Daemon does not support v2 events")));
                }
                *cursor = Some(events(client, None).await?.cursor);
            }
            Ok(Ok(Value::Bool(true)))
        }
        "daemon.unsubscribe" => {
            *cursor = None;
            Ok(Ok(Value::Bool(true)))
        }
        _ => {
            let Some(kind) = ActionKind::from_id(method) else {
                return Ok(Err(error(-32601, "Method not found")));
            };
            let Some(call) = params
                .and_then(Value::as_object)
                .filter(|map| map.len() == 1)
                .and_then(|map| map.get("call"))
            else {
                return Ok(invalid());
            };
            let Ok(call) = ActionCall::from_json(&serde_json::to_vec(call)?) else {
                return Ok(invalid());
            };
            if call.request.kind() != kind
                || (kind.mutates() && call.request_id.is_none_or(|id| id.is_nil()))
            {
                return Ok(invalid());
            }
            let reply = rpc_actions::execute_v2(client, call).await?;
            if reply.get("error").is_some() {
                return Ok(Err(
                    json!({"code":-32000,"message":"Action failed","data":reply}),
                ));
            }
            Ok(Ok(reply))
        }
    }
}

// Value normally keeps only the last occurrence. Reject ambiguous fields before
// selecting an action, including duplicates nested inside the typed call.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Strict, M::Error> {
                let mut object = serde_json::Map::new();
                while let Some((key, Strict(value))) = map.next_entry()? {
                    if object.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("Duplicate JSON field"));
                    }
                }
                Ok(Strict(Value::Object(object)))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Strict, S::Error> {
                let mut items = Vec::new();
                while let Some(Strict(value)) = seq.next_element()? {
                    items.push(value);
                }
                Ok(Strict(Value::Array(items)))
            }
            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E>(self, value: bool) -> Result<Strict, E> {
                Ok(Strict(value.into()))
            }
            fn visit_str<E>(self, value: &str) -> Result<Strict, E> {
                Ok(Strict(value.into()))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Strict, E> {
                Ok(Strict(value.into()))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Strict, E> {
                Ok(Strict(value.into()))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Strict, E> {
                Ok(Strict(value.into()))
            }
        }
        deserializer.deserialize_any(Json)
    }
}
