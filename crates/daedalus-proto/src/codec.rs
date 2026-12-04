use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME_SIZE: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum CodecError {
    #[error("frame length {0} exceeds maximum allowed {MAX_FRAME_SIZE}")]
    FrameTooLarge(usize),
    #[error("unexpected EOF")]
    Eof,
    #[error("serialization error: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    #[error("deserialization error: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// Encodes a complete, length-prefixed RPC frame for transmission or queuing.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Box<[u8]>, CodecError> {
    let mut frame = vec![0; 4];
    value.serialize(&mut rmp_serde::Serializer::new(&mut frame).with_struct_map())?;
    let payload_len = frame.len() - 4;
    if payload_len > MAX_FRAME_SIZE {
        return Err(CodecError::FrameTooLarge(payload_len));
    }
    frame[..4].copy_from_slice(&(payload_len as u32).to_be_bytes());
    Ok(frame.into_boxed_slice())
}

pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    writer.write_all(&encode_frame(value)?).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>, CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    read_frame_with_limit(reader, MAX_FRAME_SIZE).await
}

/// Reads a frame with a caller-provided payload limit up to the wire maximum.
pub async fn read_frame_with_limit<R, T>(
    reader: &mut R,
    max_payload_len: usize,
) -> Result<Option<T>, CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    let prefix_len = reader.read(&mut len_buf).await?;
    if prefix_len == 0 {
        return Ok(None);
    }
    reader
        .read_exact(&mut len_buf[prefix_len..])
        .await
        .map_err(frame_read_error)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > max_payload_len.min(MAX_FRAME_SIZE) {
        return Err(CodecError::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader
        .read_exact(&mut payload)
        .await
        .map_err(frame_read_error)?;
    let value = rmp_serde::from_slice(&payload)?;
    Ok(Some(value))
}

fn frame_read_error(error: std::io::Error) -> CodecError {
    if error.kind() == std::io::ErrorKind::UnexpectedEof {
        CodecError::Eof
    } else {
        CodecError::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_frame_matches_the_named_messagepack_wire_format() {
        #[derive(Serialize)]
        struct Reply {
            id: u64,
            name: &'static str,
        }
        let reply = Reply {
            id: 33,
            name: "fixture",
        };
        let payload = rmp_serde::to_vec_named(&reply).unwrap();
        let frame = encode_frame(&reply).unwrap();
        assert_eq!(&frame[..4], &(payload.len() as u32).to_be_bytes());
        assert_eq!(&frame[4..], payload);
    }

    #[tokio::test]
    async fn caller_can_use_a_smaller_payload_limit() {
        let frame = encode_frame(&"an ordinary RPC payload").unwrap();
        let payload_len = frame.len() - 4;
        assert!(matches!(
            read_frame_with_limit::<_, String>(&mut frame.as_ref(), payload_len - 1).await,
            Err(CodecError::FrameTooLarge(len)) if len == payload_len
        ));
        assert_eq!(
            read_frame_with_limit::<_, String>(&mut frame.as_ref(), payload_len)
                .await
                .unwrap(),
            Some("an ordinary RPC payload".to_owned())
        );
    }

    #[tokio::test]
    async fn frame_prefix_distinguishes_clean_eof_from_truncation() {
        for bytes_read in 0..4 {
            let mut stream = &[0_u8; 4][..bytes_read];
            let result = read_frame::<_, String>(&mut stream).await;
            if bytes_read == 0 {
                assert!(matches!(result, Ok(None)));
            } else {
                assert!(
                    matches!(result, Err(CodecError::Eof)),
                    "{bytes_read} bytes: {result:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn frame_prefix_can_arrive_one_byte_at_a_time() {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let value = "split prefix";
        let (written, read) = tokio::join!(
            async move { write_frame(&mut writer, &value).await },
            async move { read_frame::<_, String>(&mut reader).await }
        );
        written.unwrap();
        assert_eq!(read.unwrap().as_deref(), Some(value));
    }
}
