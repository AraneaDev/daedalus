//! Delivers what [`super::Nudges`] decides, every two seconds.

use super::{Delivery, PaneView, quiet};
use crate::registry::Registry;
use daedalus_proto::{ProtoError, WorkspaceId};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

const TICK: Duration = Duration::from_secs(2);

pub(crate) fn spawn(
    registry: Arc<Registry>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tick.tick() => run_once(&registry).await,
            }
        }
    })
}

async fn run_once(registry: &Registry) {
    let waiting = registry.with_nudges(|nudges| nudges.waiting(Instant::now()));
    let mut views = HashMap::new();
    for (workspace, name) in waiting {
        match registry.agent_nudge_target(workspace, &name).await {
            Ok(Some((_, view))) => {
                views.insert((workspace, name), view);
            }
            Ok(None) => {}
            Err(ProtoError::WorkspaceNotFound(_)) => {
                registry.with_nudges(|nudges| nudges.forget(workspace));
            }
            Err(error) => debug!(%workspace, %name, %error, "Could not look up an agent pane"),
        }
    }
    let deliveries = registry.with_nudges(|nudges| {
        nudges.due(Instant::now(), &|workspace, name| {
            views.get(&(workspace, name.to_owned())).copied()
        })
    });
    for delivery in deliveries {
        deliver(registry, delivery).await;
    }
}

async fn deliver(registry: &Registry, delivery: Delivery) {
    let (workspace, name, pane, text, nudge) = match delivery {
        Delivery::BriefExpired {
            workspace,
            name,
            brief,
        } => {
            undelivered(registry, workspace, name, brief).await;
            return;
        }
        Delivery::Nudge {
            workspace,
            name,
            pane,
            line,
        } => (workspace, name, pane, line, true),
        Delivery::Brief {
            workspace,
            name,
            pane,
            text,
        } => (workspace, name, pane, text, false),
    };
    // The pane may have changed hands or been typed into since `due` looked.
    let (handle, view) = match registry.agent_nudge_target(workspace, &name).await {
        Ok(Some(target)) => target,
        Ok(None) => {
            debug!(%workspace, %name, "Dropped a nudge for a participant without its pane");
            return;
        }
        Err(error) => {
            // The lookup failed, not the participant: keep what was due for the next window.
            debug!(%workspace, %name, %error, "Could not look up an agent pane before a nudge");
            registry.with_nudges(|nudges| nudges.failed(workspace, &name));
            return;
        }
    };
    if view.pane != pane {
        debug!(%workspace, %name, "Dropped a nudge for a pane that changed hands");
        return;
    }
    if !view.client_known {
        // Typed at a shell prompt, the line would run as a command. Offer the brief to copy.
        debug!(%workspace, %name, "Dropped a nudge for a pane not launched as an agent client");
        if !nudge {
            undelivered(registry, workspace, name, text).await;
        }
        return;
    }
    if !ready(&view, nudge) {
        registry.with_nudges(|nudges| nudges.failed(workspace, &name));
        return;
    }
    if let Err(error) = handle.paste_unattended(text.as_bytes().to_vec()).await {
        warn!(%workspace, %name, %error, "Could not type a nudge into an agent pane");
        if nudge {
            registry.with_nudges(|nudges| nudges.failed(workspace, &name));
        } else {
            // A write can fail after partial delivery. Never automatically repeat a first task.
            undelivered(registry, workspace, name, text).await;
        }
    }
}

async fn undelivered(registry: &Registry, workspace: WorkspaceId, name: String, brief: String) {
    if let Err(error) = registry
        .agent_brief_undelivered(workspace, name.clone(), brief)
        .await
    {
        warn!(%workspace, %name, %error, "Could not record an undelivered agent brief");
    }
}

fn ready(view: &PaneView, nudge: bool) -> bool {
    quiet(view, Instant::now()) && (view.nudges || !nudge)
}
