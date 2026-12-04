use super::{
    WidgetTarget,
    instances::{Change, find_widget},
    templates::{decode_text, encode},
};
use crate::client::{ClientError, DaemonClient};
use crate::commands::document_io::edit_text;
use crate::commands::workspace_config::{print_unchanged, workbench};
use daedalus_proto::workbench::WidgetTemplate;

pub(super) async fn edit(
    client: &mut DaemonClient,
    id: String,
    selection: WidgetTarget,
) -> Result<(), ClientError> {
    let workspace = selection.target.resolve(client).await?;
    let state = workbench(client, workspace).await?;
    let widget = find_widget(&state.document, &id)?;
    let template = WidgetTemplate {
        id: widget.id.clone(),
        name: widget.name.clone(),
        definition: state
            .document
            .widget_definition(widget)
            .cloned()
            .unwrap_or_default(),
    };
    let text = encode(client, template.clone()).await?;
    let edited = edit_text(&text)?;
    let saved = async {
        let draft = decode_text(client, edited.text()?).await?;
        if draft.name == template.name && draft.definition == template.definition {
            return print_unchanged(&state, selection.json);
        }
        Change::Edit {
            id,
            draft: Some(draft),
            name: None,
            display: Default::default(),
        }
        .save_at(client, workspace, state, selection.json)
        .await
    }
    .await;
    edited.finish(saved)
}
