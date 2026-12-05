use daedalus_proto::workbench::{
    CommandOutput, NamedSource, RefreshPolicy, WidgetSource, WorkspaceCommand,
};
use std::time::Duration;

pub(super) fn command_source(id: &str, script: &str) -> NamedSource {
    NamedSource {
        id: id.into(),
        source: WidgetSource::Command {
            command: WorkspaceCommand {
                argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
                env: Vec::new(),
                timeout_seconds: Some(5),
            },
            refresh: RefreshPolicy {
                interval_seconds: Some(1),
                on_runner_completion: true,
            },
            output: CommandOutput::ExitStatus,
        },
    }
}

pub(super) async fn wait_for(predicate: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(4), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("command did not reach the expected state");
}
