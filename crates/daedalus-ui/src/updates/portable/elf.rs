use std::io::{self, Read};

pub(super) fn verify(mut image: impl Read, arch: &str) -> io::Result<()> {
    let mut header = [0; 64];
    image.read_exact(&mut header)?;
    let machine = u16::from_le_bytes([header[18], header[19]]);
    if &header[..7] != b"\x7fELF\x02\x01\x01"
        || !matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3)
        || !matches!((arch, machine), ("x86_64", 62) | ("aarch64", 183))
    {
        return Err(io::Error::other("Not a compatible Linux executable"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_machine_class_byte_order_and_executable_type() {
        for (arch, machine, other) in [("x86_64", 62, "aarch64"), ("aarch64", 183, "x86_64")] {
            let mut image = [0; 64];
            image[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
            image[16] = 3;
            image[18] = machine;
            verify(&image[..], arch).unwrap();
            assert!(verify(&image[..], other).is_err());
            assert!(verify(&image[..20], arch).is_err());
            for index in [0, 4, 5, 16, 18] {
                let mut bad = image;
                bad[index] = 0;
                assert!(verify(&bad[..], arch).is_err());
            }
        }
    }
}
