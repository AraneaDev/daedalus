use super::common::fetch_failure_trace;
use crate::client::DaemonClient;
use crate::expect_ok;
use daedalus_proto::{ClientMessage, PaneId};
use uuid::Uuid;

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Detector {
    /// Explain an Agent pane without printing screen text.
    Explain { pane_id: Uuid },
    /// Re-read overrides and the verified cache.
    Reload,
    /// Verify and activate a signed update staged on this machine.
    Fetch,
}

impl Detector {
    pub(crate) async fn run(
        self,
        client: &mut DaemonClient,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let request = match self {
            Self::Explain { pane_id } => ClientMessage::ExplainDetection {
                pane_id: PaneId(pane_id),
            },
            Self::Reload => ClientMessage::ReloadDetectionRules,
            Self::Fetch => ClientMessage::FetchDetectionRules,
        };
        let daedalus_proto::ResponsePayload::DetectorReport(report) =
            client.request(request).await?
        else {
            return Err("Daemon did not return a detector report.".into());
        };
        println!("{report}");
        Ok(())
    }
}

pub(crate) async fn failure_trace(
    client: &mut DaemonClient,
    pane_id: Uuid,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    match fetch_failure_trace(client, pane_id).await? {
        Some(t) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&t)?);
            } else {
                println!("pane_id: {}", t.pane_id);
                println!("exit_code: {}", t.exit_code);
                println!("command: {}", t.command.as_deref().unwrap_or("<unknown>"));
                if let Some(cwd) = &t.cwd {
                    println!("cwd: {}", cwd.display());
                }
                if let Some(branch) = &t.git_branch {
                    println!("git_branch: {branch}");
                }
                if let Some(diff_stat) = &t.git_diff_stat {
                    println!("git_diff_stat:\n{diff_stat}");
                }
                println!("output:\n{}", t.output);
            }
        }
        None => {
            if json {
                println!("null");
            } else {
                println!("No failure trace captured for pane {pane_id}");
            }
        }
    }
    Ok(())
}

pub(crate) async fn events(
    client: &mut DaemonClient,
    pane: Option<Uuid>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    expect_ok(
        client
            .request(ClientMessage::Subscribe {
                pane_ids: pane.map(|p| vec![PaneId(p)]),
                project_setup_events: false,
            })
            .await?,
    )?;
    while let Some(evt) = client.next_event().await? {
        if json {
            println!("{}", serde_json::to_string(&evt)?);
        } else {
            println!("{evt:?}");
        }
    }
    Ok(())
}
