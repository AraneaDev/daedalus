use crate::client::DaemonClient;
use crate::{AgentStateAction, StatusAction, expect_ok, resolve_status_source};
use daedalus_proto::{ClientMessage, PaneId, StatusPublisher, WorkspaceId};

#[derive(clap::Args)]
pub(crate) struct Scope {
    /// Target a specific pane instead of a workspace.
    #[arg(long, conflicts_with_all = ["workspace", "dir"], requires = "sequence")]
    pane: Option<uuid::Uuid>,
    /// Increasing number for this source and scope, including after clear.
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    sequence: Option<u64>,
    /// Publisher credential. Defaults to DAEDALUS_STATUS_SOURCE_TOKEN for sequenced updates.
    #[arg(long, requires = "sequence")]
    source_token: Option<String>,
}

impl std::fmt::Debug for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scope")
            .field("pane", &self.pane)
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

impl Scope {
    fn publisher(self, ttl_ms: Option<u64>) -> Result<Option<StatusPublisher>, &'static str> {
        let Some(sequence) = self.sequence else {
            return Ok(None);
        };
        let source_token = self
            .source_token
            .or_else(|| std::env::var("DAEDALUS_STATUS_SOURCE_TOKEN").ok())
            .filter(|value| !value.trim().is_empty() && value.len() <= 256)
            .ok_or("Provide --source-token or DAEDALUS_STATUS_SOURCE_TOKEN (1–256 bytes).")?;
        Ok(Some(StatusPublisher {
            pane_id: self.pane.map(PaneId),
            sequence,
            source_token,
            ttl_ms,
        }))
    }
}

pub(crate) async fn execute(
    client: &mut DaemonClient,
    action: StatusAction,
) -> Result<(), Box<dyn std::error::Error>> {
    let (request, confirmation) = match action {
        StatusAction::Publish {
            preset,
            source,
            label,
            level,
            workspace,
            dir,
            detail,
            scope,
            ttl_ms,
        } => {
            let source = resolve_status_source(preset, source)?;
            let workspace_id = workspace.map(WorkspaceId);
            let root_dir = client
                .resolve_target_directory(workspace.is_some() || scope.pane.is_some(), dir)?;
            let level = level.into();
            let request = match scope.publisher(ttl_ms)? {
                Some(publisher) => ClientMessage::PublishScopedStatus {
                    workspace_id,
                    root_dir,
                    source,
                    level,
                    label,
                    detail,
                    publisher,
                },
                None => ClientMessage::PublishExternalStatus {
                    workspace_id,
                    root_dir,
                    source,
                    level,
                    label,
                    detail,
                },
            };
            (request, "published")
        }
        StatusAction::Clear {
            source,
            preset,
            workspace,
            dir,
            scope,
        } => {
            let source = resolve_status_source(preset, source)?;
            let workspace_id = workspace.map(WorkspaceId);
            let root_dir = client
                .resolve_target_directory(workspace.is_some() || scope.pane.is_some(), dir)?;
            let request = match scope.publisher(None)? {
                Some(publisher) => ClientMessage::ClearScopedStatus {
                    workspace_id,
                    root_dir,
                    source,
                    publisher,
                },
                None => ClientMessage::ClearExternalStatus {
                    workspace_id,
                    root_dir,
                    source,
                },
            };
            (request, "cleared")
        }
    };
    expect_ok(client.request(request).await?)?;
    println!("{confirmation}");
    Ok(())
}

pub(crate) async fn set_agent_state(
    client: &mut DaemonClient,
    action: AgentStateAction,
) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        AgentStateAction::Set {
            state,
            pane,
            workspace,
            dir,
        } => {
            let root_dir =
                client.resolve_target_directory(pane.is_some() || workspace.is_some(), dir)?;
            expect_ok(
                client
                    .request(ClientMessage::SetAgentState {
                        pane_id: pane.map(PaneId),
                        workspace_id: workspace.map(WorkspaceId),
                        root_dir,
                        state,
                    })
                    .await?,
            )?;
            println!("agent state set to {state}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Commands, StatusAction};
    use clap::Parser;

    #[test]
    fn scoped_status_aliases_keep_scope_and_reject_partial_flags() {
        let pane = uuid::Uuid::new_v4();
        let id = pane.to_string();
        let base = ["ctl", "status", "set", "--source", "ci", "--label", "ready"];
        let args = [
            "--pane",
            &id,
            "--sequence",
            "3",
            "--source-token",
            "private-value",
        ];
        let cli = Cli::try_parse_from([&base[..], &args, &["--ttl-ms", "5"]].concat()).unwrap();
        assert!(!format!("{:?}", cli.command).contains("private-value"));
        let Commands::Status {
            action: StatusAction::Publish { scope, ttl_ms, .. },
        } = cli.command
        else {
            panic!()
        };
        let publisher = scope.publisher(ttl_ms).unwrap().unwrap();
        assert_eq!(publisher.pane_id, Some(daedalus_proto::PaneId(pane)));
        assert_eq!(publisher.sequence, 3);
        assert_eq!(publisher.ttl_ms, Some(5));
        assert!(
            Cli::try_parse_from([&["ctl", "status", "remove", "ci"][..], &args].concat()).is_ok()
        );
        for flags in [
            &["--pane", &id][..],
            &["--source-token", "private-value"],
            &["--ttl-ms", "10"],
            &["--sequence", "0"],
            &["--sequence", "1", "--ttl-ms", "0"],
            &["--sequence", "1", "--pane", &id, "--workspace", &id],
        ] {
            assert!(Cli::try_parse_from([&base[..], flags].concat()).is_err());
        }
    }
}
