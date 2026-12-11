//! Agent teams: starting and growing a team of agent panes on one workspace.

pub(crate) mod launch;
pub(crate) mod store;
pub(crate) mod worktrees;

use daedalus_proto::ProtoError;

/// A refusal the person can act on.
pub(crate) fn invalid(message: impl Into<String>) -> ProtoError {
    ProtoError::InvalidRequest(message.into())
}
