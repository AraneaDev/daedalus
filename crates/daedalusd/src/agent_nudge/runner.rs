//! Delivers what [`super::Nudges`] decides, every two seconds.

use super::{BriefLaunch, Delivery, quiet};
use crate::registry::Registry;
use daedalus_proto::{PaneId, ProtoError, WorkspaceId, programs::SubmitKey};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout};
use tracing::{debug, warn};

const TICK: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) async fn bounded_write(
    request: impl Future<Output = Result<(), ProtoError>>,
) -> Result<(), ProtoError> {
    timeout(WRITE_TIMEOUT, request)
        .await
        .map_err(|_| ProtoError::IoError("Agent input timed out. Delivery is uncertain.".into()))?
}

pub(crate) fn spawn(
    registry: Arc<Registry>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = tick.tick() => schedule(&registry, &mut tasks).await,
                Some(result) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Err(error) = result {
                        warn!(%error, "Agent delivery task failed");
                    }
                }
            }
        }
    })
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) async fn run_once(registry: &Arc<Registry>) {
    let mut tasks = JoinSet::new();
    schedule(registry, &mut tasks).await;
    while let Some(result) = tasks.join_next().await {
        result.unwrap();
    }
}

async fn schedule(registry: &Arc<Registry>, tasks: &mut JoinSet<()>) {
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
    // A program's paste delay should not delay other panes' first tasks.
    for delivery in deliveries {
        let registry = Arc::clone(registry);
        tasks.spawn(async move { deliver(&registry, delivery).await });
    }
}

async fn deliver(registry: &Registry, delivery: Delivery) {
    let (workspace, name, pane, line) = match delivery {
        Delivery::BriefExpired {
            workspace,
            name,
            brief,
        } => {
            undelivered(registry, workspace, name, brief).await;
            return;
        }
        Delivery::Brief {
            workspace,
            name,
            pane,
            text,
            launch,
        } => {
            let result = first_task(registry, workspace, &name, pane, launch, &text).await;
            let current =
                registry.with_nudges(|n| n.finish_brief(workspace, &name, pane, launch.generation));
            if let Err(error) = result
                && current
            {
                warn!(%workspace, %name, %error, "Could not deliver the first task");
                undelivered(registry, workspace, name, text).await;
            }
            return;
        }
        Delivery::Nudge {
            workspace,
            name,
            pane,
            line,
        } => (workspace, name, pane, line),
    };
    match registry.agent_nudge_target(workspace, &name).await {
        Ok(Some((handle, view))) if view.pane == pane && view.client_known => {
            if view.nudges && quiet(&view, Instant::now()) {
                match timeout(WRITE_TIMEOUT, handle.guarded_prompt(line)).await {
                    Ok(Ok(_)) => return,
                    Err(_) => {
                        warn!(%workspace, %name, "Nudge delivery timed out");
                        return;
                    }
                    Ok(Err(error)) => warn!(%workspace, %name, %error, "Could not deliver a nudge"),
                }
            }
        }
        Ok(_) => return,
        Err(error) => {
            debug!(%workspace, %name, %error, "Could not look up an agent pane before a nudge")
        }
    }
    registry.with_nudges(|nudges| nudges.failed(workspace, &name));
}

async fn first_task(
    registry: &Registry,
    workspace: WorkspaceId,
    name: &str,
    pane: PaneId,
    launch: BriefLaunch,
    text: &str,
) -> Result<(), ProtoError> {
    let target = || async {
        registry
            .lock_agent_nudge_target(workspace, name)
            .await?
            .filter(|(_, view, _)| {
                view.pane == pane
                    && launch.matches(*view)
                    && registry
                        .with_nudges(|n| n.delivering(workspace, name, pane, launch.generation))
            })
            .ok_or_else(|| ProtoError::InvalidRequest("The participant or launch changed.".into()))
    };
    let input = launch.input;
    let generation = launch.generation;
    let (handle, _, ownership) = target().await?;
    // Keep an immediate submit in the same write so the task's own echo cannot
    // be mistaken for an approval prompt between paste and submit. Leave room
    // in a 4 KiB write for bracketed paste markers and the final key.
    const INLINE_LIMIT: usize = 4000;
    let legacy = cfg!(not(any(target_os = "linux", target_os = "macos")))
        && input.readiness.is_none()
        && input.submit_key == SubmitKey::Enter;
    if input.paste_delay_ms == 0 && (text.len() <= INLINE_LIMIT || legacy) {
        return bounded_write(handle.launch_prompt(
            generation,
            text.to_owned(),
            input.readiness,
            input.submit_key,
        ))
        .await;
    }
    // A large paste may finish after timeout. Wait for its acknowledgement before submitting.
    bounded_write(handle.launch_paste(generation, text.to_owned(), input.readiness)).await?;
    if input.paste_delay_ms == 0 {
        return bounded_write(handle.launch_submit(generation, input.submit_key)).await;
    }
    drop(ownership);
    sleep(Duration::from_millis(input.paste_delay_ms.into())).await;
    let (handle, _, _ownership) = target().await?;
    bounded_write(handle.launch_submit(generation, input.submit_key)).await
}

async fn undelivered(registry: &Registry, workspace: WorkspaceId, name: String, brief: String) {
    if let Err(error) = registry
        .agent_brief_undelivered(workspace, name.clone(), brief)
        .await
    {
        warn!(%workspace, %name, %error, "Could not record an undelivered agent brief");
    }
}
