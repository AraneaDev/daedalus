//! Private viewer bookkeeping stays out of the action journal and workspace settings.
use crate::{credential_bytes::constant_time_eq, registry::Registry};
use daedalus_proto::{
    ProtoError, WorkspaceId,
    rpc::{InboxCredential, InboxRead, InboxReads, InboxReceipt},
};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt, path::Path};
use uuid::Uuid;

const POLICY: &str = ".inbox-users.json";

fn denied() -> ProtoError {
    ProtoError::Unauthorized("A current personal inbox credential is required.".into())
}

fn unavailable() -> ProtoError {
    ProtoError::IoError("Private inbox receipts are unavailable.".into())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(result, "{byte:02x}").expect("writing to a string");
    }
    result
}

pub(super) fn digest(key: &InboxCredential) -> String {
    hex(&Sha256::digest(key.0.as_bytes()))
}

/// Reject ambiguous mappings, including duplicate JSON keys which a normal
/// map deserializer would silently overwrite.
struct Users(Vec<(Uuid, String)>);

impl<'de> Deserialize<'de> for Users {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;
        impl<'de> Visitor<'de> for Entries {
            type Value = Users;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unique inbox credentials")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Users, A::Error> {
                let mut entries = Vec::new();
                let mut users = HashSet::new();
                let mut hashes = HashSet::new();
                while let Some((user, hash)) = map.next_entry::<Uuid, String>()? {
                    if user.is_nil()
                        || !users.insert(user)
                        || hash.len() != 64
                        || !hash
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                        || !hashes.insert(hash.clone())
                    {
                        return Err(serde::de::Error::custom("invalid inbox credential map"));
                    }
                    entries.push((user, hash));
                }
                Ok(Users(entries))
            }
        }
        deserializer.deserialize_map(Entries)
    }
}

fn principal(state: &Path, key: &InboxCredential) -> Result<Uuid, ProtoError> {
    let value = key.0.strip_prefix("dinbox.").ok_or_else(denied)?;
    let id = Uuid::try_parse(value).map_err(|_| denied())?;
    if id.get_version_num() != 4
        || id.get_variant() != uuid::Variant::RFC4122
        || id.to_string() != value
    {
        return Err(denied());
    }
    let Users(entries) =
        super::machine_policy::load(state, POLICY, 64 * 1024).ok_or_else(denied)?;
    let expected = digest(key);
    entries
        .into_iter()
        .find(|(_, hash)| constant_time_eq(hash.as_bytes(), expected.as_bytes()))
        .map(|(user, _)| user)
        .ok_or_else(denied)
}

pub(super) async fn execute(
    registry: &Registry,
    credentials: std::sync::Arc<super::action_auth::Credentials>,
    grant: super::action_auth::Grant,
    key: InboxCredential,
    request: InboxRead,
) -> Result<InboxReads, ProtoError> {
    let state = registry.state_path().ok_or_else(denied)?.to_owned();
    let (state, key, user) =
        tokio::task::spawn_blocking(move || principal(&state, &key).map(|user| (state, key, user)))
            .await
            .map_err(|_| unavailable())??;
    let (workspace, mark) = match request {
        InboxRead::List { workspace_id } => (workspace_id, None),
        InboxRead::Mark {
            workspace_id,
            receipt,
        } => (workspace_id, Some(receipt)),
    };
    let (guard, bus, panes) = registry.inbox_snapshot(workspace).await?;
    tokio::task::spawn_blocking(move || {
        // Cancellation must not release the guard halfway through a merge.
        let _guard = guard;
        let resolve = || {
            credentials.check_inbox(grant, &key)?;
            principal(&state, &key)
        };
        if resolve()? != user {
            return Err(denied());
        }
        let mut retained: HashSet<_> = bus
            .completed_tasks(workspace)?
            .into_iter()
            .map(|(task_id, sequence)| InboxReceipt::Board { task_id, sequence })
            .collect();
        if let Some(InboxReceipt::Done { pane_id, revision }) = mark
            && !panes
                .iter()
                .any(|pane| pane.pane_id == pane_id && pane.visible == Some(revision))
        {
            return Err(ProtoError::InvalidRequest(
                "That completion is not visible.".into(),
            ));
        }
        // A detector override or another report can mask a retained completion.
        // Only a clear, replacement or eviction should expire its read mark.
        for pane in panes {
            retained.extend(
                pane.retained
                    .into_iter()
                    .map(|revision| InboxReceipt::Done {
                        pane_id: pane.pane_id,
                        revision,
                    }),
            );
        }
        update(&state, resolve, user, workspace, &retained, mark)
    })
    .await
    .map_err(|_| unavailable())?
}

fn update(
    state: &Path,
    resolve: impl Fn() -> Result<Uuid, ProtoError>,
    user: Uuid,
    workspace: WorkspaceId,
    live: &HashSet<InboxReceipt>,
    mark: Option<InboxReceipt>,
) -> Result<InboxReads, ProtoError> {
    let authorize = || {
        if resolve()? == user {
            Ok(())
        } else {
            Err(denied())
        }
    };
    authorize()?;
    if mark.is_some_and(|receipt| !live.contains(&receipt)) {
        return Err(ProtoError::InvalidRequest(
            "That inbox item is no longer available.".into(),
        ));
    }
    // A directory listing should not reveal which user visited which workspace.
    let slot = Sha256::new()
        .chain_update(user.as_bytes())
        .chain_update(workspace.0.as_bytes())
        .finalize();
    let suffix = format!(".inbox-{}.json", hex(&slot));
    let mut name = state.as_os_str().to_owned();
    name.push(&suffix);
    let path = Path::new(&name);
    let mut reads: InboxReads = match path.symlink_metadata() {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => InboxReads::default(),
        Err(_) => return Err(unavailable()),
        Ok(_) => {
            super::machine_policy::load(state, &suffix, 1024 * 1024).ok_or_else(unavailable)?
        }
    };
    let count = reads.receipts.len();
    reads.receipts.retain(|receipt| live.contains(receipt));
    let pruned = count != reads.receipts.len();
    let added = mark.filter(|receipt| !reads.receipts.contains(receipt));
    reads.receipts.extend(added);
    authorize()?;
    if pruned || added.is_some() {
        reads.revision = reads.revision.checked_add(1).ok_or_else(unavailable)?;
        save(path, &reads)?;
    }
    Ok(reads)
}

#[cfg(unix)]
fn save(path: &Path, reads: &InboxReads) -> Result<(), ProtoError> {
    crate::persistence::write_json_atomic(path, reads).map_err(|_| unavailable())
}

#[cfg(windows)]
fn save(path: &Path, reads: &InboxReads) -> Result<(), ProtoError> {
    use super::machine_windows::{Temporary, resolve};
    let parent = path.parent().ok_or_else(unavailable)?;
    let (directory, _) = resolve(parent, parent)?;
    let mut temp = Temporary::new(&directory)?;
    serde_json::to_writer(&mut temp.file, reads).map_err(|_| unavailable())?;
    temp.file.sync_all().map_err(|_| unavailable())?;
    temp.publish(Path::new(path.file_name().ok_or_else(unavailable)?), true)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::persistence::write_json_atomic;
    use serde_json::json;
    use tempfile::tempdir;
    use uuid::Uuid;

    #[test]
    fn inbox_reads_reject_ambiguous_or_exposed_policy() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir().unwrap();
        let state = dir.path().canonicalize().unwrap().join("state");
        let file = state.with_extension("inbox-users.json");
        let user = Uuid::new_v4();
        let key = InboxCredential(format!("dinbox.{}", Uuid::new_v4()));
        let hash = digest(&key);
        let duplicate = format!(r#"{{"{user}":"{hash}","{user}":"{hash}"}}"#);
        assert!(serde_json::from_str::<Users>(&duplicate).is_err());
        write_json_atomic(
            &file,
            &json!({user.to_string():hash, Uuid::new_v4().to_string():hash}),
        )
        .unwrap();
        assert!(principal(&state, &key).is_err());
        write_json_atomic(&file, &json!({user.to_string():hash})).unwrap();
        assert_eq!(principal(&state, &key).unwrap(), user);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(principal(&state, &key).is_err());
    }

    #[test]
    fn inbox_reads_reject_reused_role_tokens_and_automation() {
        use crate::server::action_auth::Credentials;
        let key = InboxCredential(format!("dinbox.{}", Uuid::new_v4()));
        let mut credentials = Credentials::shared(Some(key.0.clone()));
        credentials
            .configure_roles(Some("owner".into()), Some("automation".into()))
            .unwrap();
        let owner = credentials.grant_ipc("owner").unwrap();
        let automation = credentials.grant_ipc("automation").unwrap();
        assert!(credentials.check_inbox(owner, &key).is_err());
        let personal = InboxCredential(format!("dinbox.{}", Uuid::new_v4()));
        assert!(credentials.check_inbox(automation, &personal).is_err());
    }

    #[test]
    fn inbox_reads_isolate_principals() {
        let dir = tempdir().unwrap();
        let state = dir.path().canonicalize().unwrap().join("state");
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let token = || InboxCredential(format!("dinbox.{}", Uuid::new_v4()));
        let alice = token();
        let bob = token();
        let provision = |current: &InboxCredential| {
            write_json_atomic(
                &state.with_extension("inbox-users.json"),
                &json!({a.to_string(): digest(current), b.to_string():digest(&bob)}),
            )
            .unwrap();
        };
        provision(&alice);
        let id = WorkspaceId::new();
        let receipt = InboxReceipt::Board {
            task_id: Uuid::new_v4(),
            sequence: 3,
        };
        let live = HashSet::from([receipt]);
        let call = |key: &InboxCredential, mark| {
            principal(&state, key)
                .and_then(|user| update(&state, || principal(&state, key), user, id, &live, mark))
        };
        let first = call(&alice, Some(receipt)).unwrap();
        let duplicate = call(&alice, Some(receipt)).unwrap();
        assert_eq!(duplicate.revision, first.revision);
        assert_eq!(call(&alice, None).unwrap().receipts, [receipt]);
        assert!(call(&bob, None).unwrap().receipts.is_empty());
        let next = token();
        provision(&next);
        assert!(call(&alice, None).is_err());
        assert!(call(&alice, Some(receipt)).is_err());
        assert_eq!(call(&next, None).unwrap(), first);
        let after_clear = |mark| {
            update(
                &state,
                || principal(&state, &next),
                a,
                id,
                &HashSet::new(),
                mark,
            )
        };
        assert!(after_clear(Some(receipt)).is_err());
        assert!(after_clear(None).unwrap().receipts.is_empty());
        assert!(call(&next, None).unwrap().receipts.is_empty());
    }
}
