//! Snapshot the requested group once. Reused names never replace a member being watched.
use super::{Caller, POLL_INTERVAL, REQUEST_TIMEOUT, Target, pane_from_env};
use crate::client::{ClientError, DaemonClient};
use clap::Args;
use daedalus_proto::{
    ClientMessage, PaneId, ResponsePayload, WorkspaceId,
    actions_v2::{ActionCall, ActionRequest, ActionValue, HelperLink},
};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

#[derive(Debug, Args)]
pub(super) struct Helpers {
    #[command(flatten)]
    target: Target,
    /// Direct children of this pane. Defaults to the caller for agents, all helpers for people.
    #[arg(long)]
    parent: Option<Uuid>,
    /// Wait up to this many seconds for all selected helpers to finish or exit.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=86400))]
    wait: Option<u64>,
    /// Restrict the group to these helper pane UUIDs. Repeat to wait for several.
    #[arg(long)]
    helper: Vec<Uuid>,
}

async fn read(
    client: &mut DaemonClient,
    workspace_id: WorkspaceId,
    deadline: Instant,
) -> Result<Vec<HelperLink>, ClientError> {
    let call = ActionCall {
        request_id: None,
        session_id: None,
        request: ActionRequest::AutomationStatus { workspace_id },
    };
    let response = timeout_at(
        deadline,
        client.request(ClientMessage::ExecuteActionV2(Box::new(call))),
    )
    .await
    .map_err(|_| "Timed out reading the helper group.")??;
    match response {
        ResponsePayload::ActionV2(reply) => match reply.result {
            ActionValue::Automation(state) => Ok(state.helpers),
            _ => Err("The daemon did not return helper status.".into()),
        },
        other => Err(crate::unexpected_response(other)),
    }
}

fn group(
    links: Vec<HelperLink>,
    parent: Option<PaneId>,
    selected: &[Uuid],
) -> Result<Vec<HelperLink>, ClientError> {
    let members: Vec<_> = links
        .into_iter()
        .filter(|link| {
            parent.is_none_or(|id| link.parent == id)
                && (selected.is_empty() || selected.contains(&link.helper.0))
        })
        .collect();
    if selected
        .iter()
        .any(|id| !members.iter().any(|link| link.helper.0 == *id))
    {
        return Err(
            "A requested helper is absent from this group. Check the current pane IDs.".into(),
        );
    }
    Ok(members)
}

fn complete(links: &[HelperLink]) -> bool {
    links
        .iter()
        .all(|link| matches!(link.status.as_str(), "done" | "exited"))
}

impl Helpers {
    pub(super) async fn run(
        self,
        client: &mut DaemonClient,
        caller: Caller,
        json: bool,
    ) -> Result<(), ClientError> {
        let workspace = self.target.resolve_in_pane(client).await?;
        let parent = if caller.agent_token || caller.dae && self.parent.is_none() {
            let pane = pane_from_env()?;
            if self.parent.is_some_and(|id| id != pane.0) {
                return Err("Choose your own parent pane.".into());
            }
            Some(pane)
        } else {
            self.parent.map(PaneId)
        };
        let deadline = Instant::now()
            + self
                .wait
                .map(Duration::from_secs)
                .unwrap_or(REQUEST_TIMEOUT);
        let mut members = group(
            read(
                client,
                workspace,
                deadline.min(Instant::now() + REQUEST_TIMEOUT),
            )
            .await?,
            parent,
            &self.helper,
        )?;
        let ids: Vec<_> = members.iter().map(|link| link.helper.0).collect();
        if self.wait.is_some() && ids.is_empty() {
            return Err("There are no approved helpers to wait for.".into());
        }
        while self.wait.is_some() && !complete(&members) {
            let next = Instant::now() + POLL_INTERVAL;
            if next >= deadline {
                sleep_until(deadline).await;
                break;
            }
            sleep_until(next).await;
            members = group(
                read(
                    client,
                    workspace,
                    deadline.min(Instant::now() + REQUEST_TIMEOUT),
                )
                .await?,
                parent,
                &ids,
            )?;
        }
        if json {
            println!("{}", serde_json::to_string_pretty(&members)?);
        } else if members.is_empty() {
            println!("No approved helpers.");
        } else {
            for link in &members {
                println!(
                    "{} ({}) → {} ({}) · {} · {}",
                    link.parent_name,
                    link.parent,
                    link.name,
                    link.helper,
                    link.status,
                    if link.stop_with_parent {
                        "stop with parent"
                    } else {
                        "keep running"
                    }
                );
            }
        }
        if self.wait.is_some() && !complete(&members) {
            return Err("Timed out waiting for helpers. The group is still active.".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wait_never_follows_a_replacement_with_the_same_name() {
        let mut link = HelperLink {
            parent: PaneId::new(),
            parent_name: "Lead".into(),
            helper: PaneId::new(),
            name: "Reviewer".into(),
            stop_with_parent: false,
            status: "attention".into(),
        };
        let ids = [link.helper.0];
        assert!(!complete(
            &group(vec![link.clone()], Some(link.parent), &ids).unwrap()
        ));
        assert!(group(vec![link.clone()], Some(PaneId::new()), &ids).is_err());
        link.status = "done".into();
        assert!(complete(std::slice::from_ref(&link)));
        link.helper = PaneId::new();
        assert!(group(vec![link], None, &ids).is_err());
    }
}
