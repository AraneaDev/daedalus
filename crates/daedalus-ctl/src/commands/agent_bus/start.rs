use super::*;

#[derive(Debug, Args)]
#[command(
    after_help = "On a Windows daemon, run Connect-DaedalusCodex -Executable <absolute-path-to-codex.exe> in the intended PowerShell 7.5+ pane, then use -- codex. Start other programs manually."
)]
pub(super) struct Start {
    /// Temporary name for this program while it runs.
    alias: String,
    /// Existing shell pane to use.
    #[arg(long)]
    pane: Uuid,
    /// How long to wait for the program to report readiness.
    #[arg(long, default_value_t = 30_000, value_parser = clap::value_parser!(u64).range(1..=300_000))]
    timeout_ms: u64,
    /// Executable followed by its literal arguments.
    #[arg(last = true, required = true, num_args = 1.., value_name = "PROGRAM_ARG")]
    argv: Vec<String>,
}

impl Start {
    pub(super) async fn run(
        self,
        client: &mut DaemonClient,
        json: bool,
    ) -> Result<(), ClientError> {
        let request = ClientMessage::StartShellAgent {
            pane_id: PaneId(self.pane),
            alias: self.alias.clone(),
            argv: self.argv,
            timeout_ms: self.timeout_ms,
        };
        let budget = Duration::from_millis(self.timeout_ms) + REQUEST_TIMEOUT;
        let reply = timeout(budget, client.request(request))
            .await
            .map_err(|_| ClientError::from("No reply. Check the pane before trying again, as the program may have started."))??;
        let ResponsePayload::ShellAgent {
            pane_id,
            generation,
        } = reply
        else {
            return Err(unexpected_response(reply));
        };
        if json {
            println!(
                "{}",
                serde_json::json!({"alias":self.alias, "pane_id":pane_id, "generation":generation})
            );
        } else {
            println!("{} is ready in pane {pane_id}.", self.alias);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct Cli {
        #[command(flatten)]
        start: Start,
    }

    #[test]
    fn shell_agent_alias_windows_help_explains_manual_start() {
        let help = Cli::try_parse_from(["start", "--help"])
            .unwrap_err()
            .to_string();
        assert!(help.contains("Windows daemon"));
        assert!(help.contains("manually"));
    }

    #[test]
    fn shell_agent_alias_requires_explicit_pane_and_literal_program() {
        let pane = Uuid::nil().to_string();
        let args = ["start", "review", "--pane", &pane, "--timeout-ms", "250"];
        assert!(Cli::try_parse_from(args).is_err());
        assert!(Cli::try_parse_from(["start", "review", "--", "codex"]).is_err());
        let start = Cli::parse_from(args.into_iter().chain(["--", "codex", "--json", "a b"])).start;
        assert_eq!(start.argv, ["codex", "--json", "a b"]);
        assert_eq!(start.timeout_ms, 250);
    }
}
