use daedalus_proto::ProtoError;

#[derive(Debug)]
pub(super) enum RpcError {
    Disconnected,
    TimedOut,
    Proto(ProtoError),
}
