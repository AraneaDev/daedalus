use daedalus_proto::ProtoError;

#[derive(Debug)]
pub(super) enum RpcError {
    Disconnected,
    TimedOut,
    Proto(ProtoError),
}

/// Turns a daemon rejection into a displayable message, and leaves connection loss as the
/// outer error so the caller can still abort the session.
pub(super) fn split_rpc_error<T>(
    result: Result<T, RpcError>,
) -> Result<Result<T, String>, RpcError> {
    match result {
        Ok(value) => Ok(Ok(value)),
        Err(RpcError::Proto(error)) => Ok(Err(error.to_string())),
        Err(error) => Err(error),
    }
}
