#[cfg(unix)]
use super::PaneHandle;
use super::Registry;
#[cfg(unix)]
use daedalus_proto::{AgentState, ProgramState};
use daedalus_proto::{PaneId, ProtoError, ResponsePayload};
use std::sync::{Arc, Weak};
#[cfg(any(test, unix))]
use tokio::time::sleep;
use tokio::time::{Duration, timeout};
use uuid::Uuid;

pub(super) struct Entry {
    binding: Binding,
    // Only the waiting request owns a strong reference. A dropped future
    // releases its reservation without needing to lock the registry in Drop.
    startup: Option<Weak<()>>,
}

impl Entry {
    fn cancelled(&self) -> bool {
        self.startup
            .as_ref()
            .is_some_and(|owner| owner.strong_count() == 0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding {
    pane_id: PaneId,
    generation: Uuid,
}

impl Binding {
    fn response(self) -> ResponsePayload {
        ResponsePayload::ShellAgent {
            pane_id: self.pane_id,
            generation: self.generation,
        }
    }
}

fn invalid(message: &str) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}

#[cfg(unix)]
fn command_line(argv: &[String]) -> Result<String, ProtoError> {
    // An external launcher keeps shell builtins (especially exec and exit)
    // from replacing the interactive session. env interprets NAME=... itself.
    if argv
        .first()
        .is_none_or(|s| s.trim().is_empty() || s.contains('=') || s.starts_with('-'))
    {
        return Err(invalid("Specify an executable to start."));
    }
    let mut command = String::from("'/usr/bin/env' '--'");
    for arg in argv {
        if arg.chars().any(char::is_control) || arg.len() > 4096 {
            return Err(invalid(
                "Use single-line arguments without control characters.",
            ));
        }
        command.push_str(" '");
        command.push_str(&arg.replace('\'', "'\\''"));
        command.push('\'');
        if command.len() > 4094 {
            return Err(invalid("The quoted shell command is too long."));
        }
    }
    Ok(command)
}

impl Registry {
    pub(crate) async fn start_shell_agent(
        &self,
        pane_id: PaneId,
        alias: String,
        argv: Vec<String>,
        timeout_ms: u64,
    ) -> Result<ResponsePayload, ProtoError> {
        if !(1..=300_000).contains(&timeout_ms) {
            return Err(invalid("Choose a readiness timeout from 1 to 300000 ms."));
        }
        timeout(Duration::from_millis(timeout_ms), self.launch_in_shell(pane_id, alias, argv))
            .await
            .unwrap_or_else(|_| Err(invalid("Readiness timed out. Check the pane before trying again, as the program may still be running.")))
    }

    async fn launch_in_shell(
        &self,
        pane_id: PaneId,
        alias: String,
        argv: Vec<String>,
    ) -> Result<ResponsePayload, ProtoError> {
        if alias.is_empty()
            || alias.len() > 64
            || alias.starts_with('-')
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || Uuid::parse_str(&alias).is_ok()
        {
            return Err(invalid(
                "Choose a non-UUID alias of up to 64 letters, digits, dots, underscores or hyphens.",
            ));
        }
        #[cfg(windows)]
        if !matches!(argv.as_slice(), [name] if name == "codex") {
            return Err(invalid(
                "Windows supports only an explicitly linked Codex session. Start other programs manually.",
            ));
        }
        #[cfg(unix)]
        let command = command_line(&argv)?;

        // Keep reservation and command submission atomic. Release both locks
        // before waiting so other panes can start or move during initialization.
        let owner = Arc::new(());
        let (pane, binding) = {
            let mut aliases = self.shell_aliases.lock().await;
            let panes = self.panes.read().await;
            aliases.retain(|_, entry| {
                !entry.cancelled() && panes.contains_key(&entry.binding.pane_id)
            });
            if let Some(old) = aliases.get(&alias)
                && (old.startup.is_some()
                    || panes[&old.binding.pane_id]
                        .shell_generation(old.binding.generation)
                        .await
                        .is_ok())
            {
                return Err(invalid("This alias is already in use."));
            }
            let pane = panes
                .get(&pane_id)
                .cloned()
                .ok_or(ProtoError::PaneNotFound(pane_id))?;
            #[cfg(windows)]
            for entry in aliases.values().filter(|e| e.binding.pane_id == pane_id) {
                if entry.startup.is_some()
                    || pane
                        .shell_generation(entry.binding.generation)
                        .await
                        .is_ok()
                {
                    return Err(invalid("This pane already has a linked session."));
                }
            }
            #[cfg(windows)]
            let generation = Uuid::new_v4();
            #[cfg(unix)]
            let generation = pane
                .shell_start(
                    command,
                    daedalus_proto::agent_launch_preset(&argv[0]).map(str::to_owned),
                    argv[0].clone(),
                )
                .await?;
            let binding = Binding {
                pane_id,
                generation,
            };
            aliases.retain(|_, old| old.binding.pane_id != pane_id);
            aliases.insert(
                alias.clone(),
                Entry {
                    binding,
                    startup: Some(Arc::downgrade(&owner)),
                },
            );
            (pane, binding)
        };
        #[cfg(windows)]
        let result = pane
            .connect_codex(binding.generation)
            .await
            .map(|()| binding.response());
        #[cfg(unix)]
        let result = wait_ready(&pane, binding).await;
        let mut aliases = self.shell_aliases.lock().await;
        let Some(entry) = aliases
            .get_mut(&alias)
            .filter(|entry| entry.binding == binding)
        else {
            return Err(invalid("The named agent has exited or changed."));
        };
        if result.is_ok() {
            entry.startup = None;
        } else {
            aliases.remove(&alias);
        }
        result
    }

    pub(crate) async fn resolve_shell_agent(
        &self,
        alias: &str,
    ) -> Result<ResponsePayload, ProtoError> {
        let mut aliases = self.shell_aliases.lock().await;
        let entry = aliases
            .get(alias)
            .ok_or_else(|| invalid("Unknown agent alias."))?;
        if entry.cancelled() {
            aliases.remove(alias);
            return Err(invalid("Agent startup was cancelled."));
        }
        if entry.startup.is_some() {
            return Err(invalid("The agent is still starting."));
        }
        let binding = entry.binding;
        if let Ok(pane) = self.get_pane(binding.pane_id).await {
            match pane.shell_generation(binding.generation).await {
                Ok(true) => return Ok(binding.response()),
                Ok(false) => return Err(invalid("The agent is still starting.")),
                Err(_) => {}
            }
        }
        aliases.remove(alias);
        Err(invalid("The named agent has exited or changed."))
    }
}

#[cfg(unix)]
async fn wait_ready(pane: &PaneHandle, binding: Binding) -> Result<ResponsePayload, ProtoError> {
    loop {
        if pane.shell_generation(binding.generation).await? {
            let summary = pane.summary().await?;
            let ready = match (summary.program_status.map(|s| s.state), summary.agent_state) {
                (Some(ProgramState::Blocked | ProgramState::Error), _)
                | (None, Some(AgentState::WaitingForApproval | AgentState::Error)) => {
                    return Err(invalid(
                        "Program startup is blocked or failed. Check the pane.",
                    ));
                }
                (Some(ProgramState::Idle), _) | (None, Some(AgentState::Idle)) => true,
                _ => false,
            };
            if ready && pane.shell_generation(binding.generation).await? {
                return Ok(binding.response());
            }
        }
        sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(test)]
mod tests;
