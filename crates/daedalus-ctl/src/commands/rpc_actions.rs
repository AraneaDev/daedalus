use crate::client::{ClientError, DaemonClient};
use clap::Subcommand;
use daedalus_proto::actions::{ActionRequest, ClientActionSource, VERSION, catalog, error_code};
use daedalus_proto::{ClientMessage, ProtoError, ResponsePayload};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Print the action catalog and JSON schemas.
    List,
    /// Read recent action events after a cursor.
    Events {
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// Execute a typed JSON action from a file or standard input.
    Run {
        #[arg(long, default_value = "-")]
        file: PathBuf,
    },
}

pub(crate) fn print_catalog() -> Result<(), ClientError> {
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "version": VERSION,
            "actions": catalog()
        }))?
    );
    Ok(())
}

pub(crate) async fn events(client: &mut DaemonClient, after: u64) -> Result<(), ClientError> {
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
    let result = match serde_json::from_str::<ActionRequest>(&input) {
        Ok(request) => execute(client, request).await?,
        Err(_) => error("invalid_request", "Input does not match an action schema."),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(result.get("error").is_none())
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
