use super::{ClientError, DaemonClient, unexpected_response};
use daedalus_proto::{AgentState, ClientMessage, ObservedTurn, PaneId, ResponsePayload};
use std::str::FromStr;
use tokio::time::{Duration, sleep, timeout};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub(crate) enum Address {
    Pane(PaneId),
    Alias(String),
}

impl FromStr for Address {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        if let Some(alias) = value.strip_prefix('@').filter(|v| !v.trim().is_empty()) {
            return Ok(Self::Alias(alias.to_owned()));
        }
        value
            .parse()
            .map(|id| Self::Pane(PaneId(id)))
            .map_err(|_| "expected a pane UUID or @alias".to_owned())
    }
}

impl Address {
    pub(super) async fn resolve(
        &self,
        client: &mut DaemonClient,
    ) -> Result<(PaneId, Option<Uuid>), ClientError> {
        match self {
            Self::Pane(id) => Ok((*id, None)),
            Self::Alias(alias) => match client
                .request(ClientMessage::ResolveShellAgent {
                    alias: alias.clone(),
                })
                .await?
            {
                ResponsePayload::ShellAgent {
                    pane_id,
                    generation,
                } => Ok((pane_id, Some(generation))),
                other => Err(unexpected_response(other)),
            },
        }
    }
}

pub(crate) fn condition(value: &str) -> Result<AgentState, String> {
    match value {
        "idle" => Ok(AgentState::Idle),
        "working" | "thinking" => Ok(AgentState::Thinking),
        _ => Err("expected idle or working".into()),
    }
}

pub(super) async fn send(
    client: &mut DaemonClient,
    address: Address,
    expected: AgentState,
    text: String,
    keys: Vec<String>,
    seconds: Option<u64>,
) -> Result<(), ClientError> {
    let wait = async {
        let (pane_id, generation) = address.resolve(client).await?;
        let request = ClientMessage::SendObserved {
            pane_id,
            generation,
            expected,
            text,
            keys,
        };
        let ResponsePayload::ObservedTurn { turn, mut state } = client.request(request).await?
        else {
            return Err::<(), ClientError>(
                "Unexpected send response. Check the pane before retrying.".into(),
            );
        };
        println!("{turn}");
        loop {
            match state {
                ObservedTurn::Complete => return Ok(()),
                ObservedTurn::Blocked => return Err("Agent blocked during the turn.".into()),
                ObservedTurn::Replaced => return Err("Agent replaced during the turn.".into()),
                ObservedTurn::Pending if seconds.is_none() => return Ok(()),
                ObservedTurn::Pending => {}
            }
            sleep(Duration::from_millis(100)).await;
            state = match client
                .request(ClientMessage::ObserveTurn { pane_id, turn })
                .await?
            {
                ResponsePayload::ObservedTurn { turn: id, state } if id == turn => state,
                other => return Err(unexpected_response(other)),
            };
        }
    };
    timeout(Duration::from_secs(seconds.unwrap_or(30)), wait).await
        .map_err(|_| "Timed out observing the agent. Delivery may have occurred. Inspect the pane before retrying.")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn send_observed_turn_parses_only_explicit_conditions_and_addresses() {
        assert_eq!(condition("working"), Ok(AgentState::Thinking));
        assert_eq!(condition("idle"), Ok(AgentState::Idle));
        assert!(condition("error").is_err());
        assert!(matches!("@builder".parse::<Address>(), Ok(Address::Alias(a)) if a == "builder"));
        assert!("builder".parse::<Address>().is_err());
        assert!("@".parse::<Address>().is_err());
        assert!(matches!(
            Uuid::new_v4().to_string().parse::<Address>(),
            Ok(Address::Pane(_))
        ));
    }
}
