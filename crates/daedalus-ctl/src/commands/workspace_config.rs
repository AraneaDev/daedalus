use super::common::print_persistence_warning;
use super::document_io::{edit_text, read_input, write_output};
use super::workspace::persistence_warning;
use super::workspace_target::Target;
use crate::client::{ClientError, DaemonClient};
use crate::unexpected_response;
use clap::Args;
use daedalus_proto::workbench::{
    ConflictChoice, WorkbenchState, WorkspaceDocument, WorkspaceImportPreview,
    WorkspaceImportSource,
};
use daedalus_proto::{ClientMessage, ResponsePayload, WorkspaceId};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct Configure {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    json: bool,
    /// Edit a copy of the settings using VISUAL or EDITOR.
    #[arg(long)]
    edit: bool,
}

impl Configure {
    pub async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let id = self.target.resolve(client).await?;
        if self.edit {
            let current = workbench(client, id).await?;
            let text = export(client, id).await?;
            let snapshot = preview_text(client, id, text.clone()).await?;
            // The editor must see the same document used for the save guard.
            if snapshot.revision != current.revision
                || snapshot.current != current.document
                || snapshot.incoming != current.document
            {
                return Err("Workspace changed while opening the editor. Retry configure.".into());
            }

            let draft = edit_text(&text)?;
            let saved = async {
                let document = preview_text(client, id, draft.text()?).await?.incoming;
                if document == current.document {
                    return print_unchanged(&current, self.json);
                }
                let state = if current.revision == 0 && current.repo_baseline.is_none() {
                    // At revision zero siblings can update inherited assignments
                    // without changing our revision. This existing import RPC
                    // checks the original assignments under the setup write gate.
                    applied(
                        client
                            .request(ClientMessage::ApplyWorkspaceImport {
                                workspace_id: id,
                                revision: current.revision,
                                expected_assignments: Some(current.document.assignments),
                                incoming: document,
                                linked: false,
                                resolutions: BTreeMap::new(),
                            })
                            .await?,
                    )?
                } else {
                    // Versioned or already-linked documents own their assignments.
                    update(client, id, current.revision, document).await?
                };
                print_state(&state, self.json)
            }
            .await;
            return draft.finish(saved);
        }
        if self.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&workbench(client, id).await?)?
            );
        } else {
            print!("{}", export(client, id).await?);
        }
        Ok(())
    }
}

#[derive(Debug, Args)]
pub(crate) struct Import {
    #[command(flatten)]
    target: Target,
    /// Create a workspace in this daemon-host directory instead of updating one.
    #[arg(long, conflicts_with_all = ["workspace", "dir"])]
    new: Option<PathBuf>,
    #[arg(long, conflicts_with = "repo", required_unless_present = "repo")]
    file: Option<PathBuf>,
    #[arg(long)]
    repo: bool,
    #[arg(long, requires = "repo")]
    copy: bool,
    #[command(flatten)]
    options: ApplyOptions,
}

impl Import {
    pub async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let source = match self.file {
            Some(path) => WorkspaceImportSource::Text(read_input(&path)?),
            None => WorkspaceImportSource::Repo,
        };
        if let Some(root_dir) = self.new {
            let preview = match client
                .request(ClientMessage::PreviewWorkspaceCreation {
                    root_dir: client.resolve_directory(Some(root_dir))?,
                    source,
                    linked: self.repo && !self.copy,
                })
                .await?
            {
                ResponsePayload::WorkspaceCreationPreview(preview) => preview,
                response => return Err(unexpected_response(response)),
            };
            if self.options.dry_run {
                if self.options.json {
                    println!("{}", serde_json::to_string_pretty(&preview)?);
                } else {
                    println!(
                        "Create {} in {}",
                        preview.incoming.name,
                        preview.root_dir.display()
                    );
                }
                return Ok(());
            }
            let warning = persistence_warning(client).await?;
            return match client
                .request(ClientMessage::ApplyWorkspaceCreation { preview })
                .await?
            {
                ResponsePayload::WorkbenchCreated(workspace) => {
                    if self.options.json {
                        println!("{}", serde_json::to_string_pretty(&workspace.id)?);
                    } else {
                        println!("{}", workspace.id);
                    }
                    print_persistence_warning(warning);
                    Ok(())
                }
                response => Err(unexpected_response(response)),
            };
        }
        let id = self.target.resolve(client).await?;
        import(client, id, source, self.repo && !self.copy, self.options).await
    }
}

#[derive(Debug, Args)]
pub(crate) struct Export {
    #[command(flatten)]
    target: Target,
    #[arg(long)]
    file: Option<PathBuf>,
}

impl Export {
    pub async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let id = self.target.resolve(client).await?;
        write_output(self.file.as_deref(), &export(client, id).await?)
    }
}

#[derive(Debug, Args)]
pub(crate) struct Update {
    #[command(flatten)]
    target: Target,
    #[command(flatten)]
    options: ApplyOptions,
}

impl Update {
    pub async fn run(self, client: &mut DaemonClient) -> Result<(), ClientError> {
        let id = self.target.resolve(client).await?;
        if workbench(client, id).await?.repo_baseline.is_none() {
            return Err("This workspace has no repo link. Use workspace import --repo to import the shared file first.".into());
        }
        import(client, id, WorkspaceImportSource::Repo, true, self.options).await
    }
}

#[derive(Debug, Args)]
struct ApplyOptions {
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    json: bool,
    /// Resolve a conflict with /field/path=local or /field/path=incoming.
    #[arg(long, value_parser = parse_resolution)]
    resolve: Vec<(String, ConflictChoice)>,
}

fn parse_resolution(value: &str) -> Result<(String, ConflictChoice), String> {
    let (path, side) = value
        .rsplit_once('=')
        .ok_or("Use /field/path=local or /field/path=incoming")?;
    let choice = match side {
        "local" => ConflictChoice::Local,
        "incoming" => ConflictChoice::Incoming,
        _ => return Err("Choose local or incoming".into()),
    };
    Ok((path.into(), choice))
}

async fn import(
    client: &mut DaemonClient,
    id: WorkspaceId,
    source: WorkspaceImportSource,
    linked: bool,
    options: ApplyOptions,
) -> Result<(), ClientError> {
    let preview = match client
        .request(ClientMessage::PreviewWorkspaceImport {
            workspace_id: id,
            source,
            linked,
        })
        .await?
    {
        ResponsePayload::WorkspaceImportPreview(preview) => preview,
        response => return Err(unexpected_response(response)),
    };
    let resolutions = options.resolve.into_iter().collect::<BTreeMap<_, _>>();
    let preview = resolve_import_preview(client, preview, &resolutions).await?;
    if options.dry_run || !preview.conflicts.is_empty() {
        if options.json {
            println!("{}", serde_json::to_string_pretty(&preview)?);
        } else {
            println!(
                "{} → {} (revision {})",
                preview.current.name, preview.proposed.name, preview.revision
            );
            println!(
                "{} assignments, {} widgets, {} templates",
                preview.proposed.assignments.len(),
                preview.proposed.widgets.len(),
                preview.proposed.templates.len()
            );
            for conflict in &preview.conflicts {
                println!("Conflict at {}", conflict.path);
            }
        }
        if !options.dry_run {
            return Err("Resolve the listed conflicts and apply again.".into());
        }
        return Ok(());
    }
    let state = applied(
        client
            .request(ClientMessage::ApplyWorkspaceImport {
                workspace_id: id,
                revision: preview.revision,
                expected_assignments: Some(preview.current.assignments),
                incoming: preview.incoming,
                linked,
                resolutions,
            })
            .await?,
    )?;
    print_state(&state, options.json)
}

async fn preview_text(
    client: &mut DaemonClient,
    id: WorkspaceId,
    text: String,
) -> Result<WorkspaceImportPreview, ClientError> {
    match client
        .request(ClientMessage::PreviewWorkspaceImport {
            workspace_id: id,
            source: WorkspaceImportSource::Text(text),
            linked: false,
        })
        .await?
    {
        ResponsePayload::WorkspaceImportPreview(preview) => Ok(preview),
        response => Err(unexpected_response(response)),
    }
}

async fn resolve_import_preview(
    client: &mut DaemonClient,
    preview: WorkspaceImportPreview,
    resolutions: &BTreeMap<String, ConflictChoice>,
) -> Result<WorkspaceImportPreview, ClientError> {
    if resolutions.is_empty() || preview.conflicts.is_empty() {
        return Ok(preview);
    }
    match client
        .request(ClientMessage::ResolveWorkspaceImport {
            workspace_id: preview.workspace_id,
            revision: preview.revision,
            incoming: preview.incoming,
            linked: preview.linked,
            resolutions: resolutions.clone(),
        })
        .await?
    {
        ResponsePayload::WorkspaceImportPreview(preview) => Ok(preview),
        response => Err(unexpected_response(response)),
    }
}

pub(super) async fn workbench(
    client: &mut DaemonClient,
    id: WorkspaceId,
) -> Result<WorkbenchState, ClientError> {
    match client
        .request(ClientMessage::GetWorkbench { workspace_id: id })
        .await?
    {
        ResponsePayload::Workbench(state) => Ok(state),
        response => Err(unexpected_response(response)),
    }
}

pub(super) async fn update(
    client: &mut DaemonClient,
    id: WorkspaceId,
    revision: u64,
    document: WorkspaceDocument,
) -> Result<WorkbenchState, ClientError> {
    update_workbench(client, id, revision, document, None).await
}

pub(super) async fn update_widgets(
    client: &mut DaemonClient,
    id: WorkspaceId,
    revision: u64,
    document: WorkspaceDocument,
) -> Result<WorkbenchState, ClientError> {
    update_workbench(
        client,
        id,
        revision,
        document,
        Some(daedalus_proto::workbench::WorkbenchEdit::Widgets),
    )
    .await
}

async fn update_workbench(
    client: &mut DaemonClient,
    id: WorkspaceId,
    revision: u64,
    document: WorkspaceDocument,
    edit: Option<daedalus_proto::workbench::WorkbenchEdit>,
) -> Result<WorkbenchState, ClientError> {
    applied(
        client
            .request(ClientMessage::UpdateWorkbench {
                workspace_id: id,
                revision,
                document,
                layout_only: false,
                edit,
            })
            .await?,
    )
}

fn applied(response: ResponsePayload) -> Result<WorkbenchState, ClientError> {
    match response {
        ResponsePayload::Workbench(state) => Ok(state),
        ResponsePayload::WorkbenchConflict(state) => Err(format!(
            "Workspace changed at revision {}. Review it and retry.",
            state.revision
        )
        .into()),
        response => Err(unexpected_response(response)),
    }
}

async fn export(client: &mut DaemonClient, id: WorkspaceId) -> Result<String, ClientError> {
    match client
        .request(ClientMessage::ExportWorkspace { workspace_id: id })
        .await?
    {
        ResponsePayload::WorkbenchToml(text) => Ok(text),
        response => Err(unexpected_response(response)),
    }
}

pub(super) fn print_state(state: &WorkbenchState, json: bool) -> Result<(), ClientError> {
    if json {
        println!("{}", serde_json::to_string_pretty(state)?);
    } else {
        println!(
            "{} saved at revision {}",
            state.document.name, state.revision
        );
    }
    Ok(())
}

pub(super) fn print_unchanged(state: &WorkbenchState, json: bool) -> Result<(), ClientError> {
    if json {
        print_state(state, true)?;
    } else {
        println!(
            "{} unchanged at revision {}",
            state.document.name, state.revision
        );
    }
    Ok(())
}
