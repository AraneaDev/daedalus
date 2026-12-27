#![cfg(target_os = "linux")]

use accessibility_bus::{
    message::{Flags, Header, NATIVE_ENDIAN_SIG, Type},
    zvariant::{Value, serialized::Context, to_bytes},
};

fn decode(flags: u8, code: u8) -> Result<(u8, String), Box<dyn std::error::Error>> {
    let primary = (NATIVE_ENDIAN_SIG, Type::Signal, flags, 1u8, 0u32, 1u32);
    let fields = vec![(code, Value::from(42u32)), (3u8, Value::from("Changed"))];
    let encoded = to_bytes(
        Context::new_dbus(NATIVE_ENDIAN_SIG.into(), 0),
        &(primary, fields),
    )?;
    let (header, _): (Header<'_>, _) = encoded.deserialize()?;
    Ok((
        header.primary().flags().bits(),
        header.member().unwrap().to_string(),
    ))
}

#[test]
fn ignores_extension_field_and_preserves_known_fields() {
    assert_eq!(decode(0, 42).unwrap(), (0, "Changed".to_string()));
}

#[test]
fn ignores_extension_flags_and_preserves_known_bits() {
    let known = Flags::NoReplyExpected as u8;
    assert_eq!(decode(known | 0x80, 9).unwrap().0, known);
}

#[test]
fn rejects_reserved_code_and_mistyped_known_fields() {
    assert!(decode(0, 0).is_err());
    assert!(decode(0, 1).is_err());
}
