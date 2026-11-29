use crate::client::{ClientError, DaemonClient};
use clap::Subcommand;
use daedalus_proto::actions::{ActionRequest, ClientActionSource, VERSION, catalog, error_code};
use daedalus_proto::actions_v2::{self, ActionCall, EventCursor};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use serde_json::{Value, json};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Print the action catalog and JSON schemas.
    List {
        #[arg(long, default_value_t = VERSION, value_parser = clap::value_parser!(u32).range(1..=2))]
        version: u32,
    },
    /// Read recent action events after a cursor.
    Events {
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// Use the v2 event feed and its daemon epoch.
        #[arg(long)]
        v2: bool,
        /// Resume in this daemon epoch. Implies the v2 event feed.
        #[arg(long)]
        epoch: Option<Uuid>,
    },
    /// Execute a typed JSON action from a file or standard input.
    Run {
        #[arg(long, default_value = "-")]
        file: PathBuf,
    },
}

pub(crate) fn print_catalog(version: u32) -> Result<(), ClientError> {
    let actions = if version == actions_v2::VERSION {
        actions_v2::catalog()
    } else {
        catalog().into()
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({ "version": version, "actions": actions }))?
    );
    Ok(())
}

pub(crate) async fn events(
    client: &mut DaemonClient,
    after: u64,
    v2: bool,
    epoch: Option<Uuid>,
) -> Result<(), ClientError> {
    if v2 || epoch.is_some() {
        if after != 0 && epoch.is_none() {
            return Err("Pass --epoch to resume the v2 action feed.".into());
        }
        if !supports_v2(client, None).await? {
            return Err("The daemon does not support the v2 action feed.".into());
        }
        let after = epoch.map(|epoch| EventCursor {
            epoch,
            sequence: after,
        });
        return match client
            .request(ClientMessage::ReadActionEventsV2 { after })
            .await?
        {
            ResponsePayload::ActionEventsV2(page) => {
                println!("{}", serde_json::to_string(&page)?);
                Ok(())
            }
            _ => Err("Unexpected v2 action events reply from the daemon.".into()),
        };
    }
    if !supported(client).await? {
        return Err("The daemon does not support this action API version.".into());
    }
    match client
        .request(ClientMessage::ReadActionEvents { after })
        .await?
    {
        ResponsePayload::ActionEvents(page) => {
            println!("{}", serde_json::to_string(&page)?);
            Ok(())
        }
        _ => Err("Unexpected action events reply from the daemon.".into()),
    }
}

async fn supported(client: &mut DaemonClient) -> Result<bool, ClientError> {
    Ok(
        matches!(client.request(ClientMessage::Ping).await?, ResponsePayload::Pong(info)
        if info.action_api_version == Some(VERSION)),
    )
}

pub(crate) async fn run(client: &mut DaemonClient, file: PathBuf) -> Result<bool, ClientError> {
    let input = super::document_io::read_input(&file)?;
    // An envelope carries the v2 request under `request`. A plain action remains v1.
    let result = match serde_json::from_str::<Value>(&input) {
        Ok(value) if value.get("request").is_some() => {
            match serde_json::from_str::<ActionCall>(&input) {
                Ok(call) => execute_v2(client, call).await?,
                Err(_) => error(
                    "invalid_request",
                    "Input does not match a v2 action schema.",
                ),
            }
        }
        Ok(_) => match serde_json::from_str::<ActionRequest>(&input) {
            Ok(request) => execute(client, request).await?,
            Err(_) => error("invalid_request", "Input does not match an action schema."),
        },
        Err(_) => error("invalid_request", "Input must be a JSON action."),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(result.get("error").is_none())
}

pub(super) async fn supports_v2(
    client: &mut DaemonClient,
    action: Option<&str>,
) -> Result<bool, ClientError> {
    Ok(
        matches!(client.request(ClientMessage::Ping).await?, ResponsePayload::Pong(info)
        if !info.action_v2_ids.is_empty()
            && action.is_none_or(|id| info.action_v2_ids.iter().any(|entry| entry == id))),
    )
}

async fn execute_v2(client: &mut DaemonClient, call: ActionCall) -> Result<Value, ClientError> {
    if !supports_v2(client, Some(call.request.id())).await? {
        return Ok(error(
            "unsupported",
            "The daemon does not advertise this v2 action.",
        ));
    }
    let request_id = call.request_id.filter(|id| !id.is_nil());
    let mutates = call.request.mutates();
    if mutates && request_id.is_none() {
        return Ok(error(
            "invalid_request",
            "Mutations require a non-nil request_id.",
        ));
    }
    match client
        .request(ClientMessage::ExecuteActionV2(Box::new(call)))
        .await
    {
        Ok(ResponsePayload::ActionV2(reply)) => Ok(serde_json::to_value(reply)?),
        Ok(_) => Ok(error(
            "protocol_error",
            "Unexpected action reply from the daemon.",
        )),
        Err(err) if err.downcast_ref::<ProtoError>().is_some() => {
            let proto = err.downcast_ref::<ProtoError>().unwrap();
            Ok(error(
                error_code(proto),
                "The daemon could not execute the action.",
            ))
        }
        Err(_) if mutates => Ok(json!({
            "request_id": request_id,
            "error": {
                "code": "ambiguous",
                "message": "The connection ended before acknowledgement. Reconcile from daemon state before retrying with the same request ID."
            }
        })),
        Err(err) => Err(err),
    }
}

async fn execute(client: &mut DaemonClient, request: ActionRequest) -> Result<Value, ClientError> {
    if !supported(client).await? {
        return Ok(error(
            "unsupported",
            "The daemon does not support this action API version.",
        ));
    }

    match client
        .request(ClientMessage::ExecuteActionFrom {
            request,
            source: ClientActionSource::Cli,
        })
        .await
    {
        Ok(ResponsePayload::Action(result)) => Ok(json!({"result": result})),
        Ok(_) => Ok(error(
            "protocol_error",
            "Unexpected action reply from the daemon.",
        )),
        Err(err) => {
            if let Some(proto) = err.downcast_ref::<ProtoError>() {
                Ok(error(
                    error_code(proto),
                    "The daemon could not execute the action.",
                ))
            } else {
                Err(err)
            }
        }
    }
}

fn error(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}
