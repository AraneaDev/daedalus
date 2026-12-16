//! Offline rule updates. The administrator pins the publisher key independently
//! of the feed. Reauthenticate the cache on every load, including after restart.
use super::rules::Rules;
use base64::prelude::*;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
};

const CACHE: &str = "providers.cache.json";
const FEED: &str = "providers.feed.json";
const PIN: &str = "providers.pub";
const MAX_ENVELOPE: u64 = 128 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u64,
    rules: String,
    signature: String,
}

fn message(version: u64, rules: &str) -> Vec<u8> {
    [
        b"daedalus-providers-v1\0".as_slice(),
        &version.to_be_bytes(),
        rules.as_bytes(),
    ]
    .concat()
}

fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.to_string()),
        Ok(meta) if !meta.is_file() => return Err("expected a regular rule file".into()),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("rule file exceeds size limit".into());
    }
    Ok(Some(bytes))
}

fn verify(dir: &Path, bytes: &[u8]) -> Result<(u64, String), String> {
    let Envelope {
        version,
        rules,
        signature,
    } = serde_json::from_slice(bytes).map_err(|_| "invalid signed rule envelope")?;
    if version == 0 {
        return Err("expected a positive rule version".into());
    }
    let pin = read(&dir.join(PIN), 128)?.ok_or("missing providers.pub")?;
    let pin = std::str::from_utf8(&pin).map_err(|_| "invalid providers.pub")?;
    let key = BASE64_STANDARD
        .decode(pin.trim())
        .map_err(|_| "invalid providers.pub")?;
    let signature = BASE64_STANDARD
        .decode(signature)
        .map_err(|_| "invalid rule signature")?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&message(version, &rules), &signature)
        .map_err(|_| "invalid rule signature")?;
    super::provider::validate(&rules)?;
    Ok((version, rules))
}

fn load(dir: &Path) -> Result<Option<(u64, String)>, String> {
    read(&dir.join(CACHE), MAX_ENVELOPE)?
        .map(|bytes| verify(dir, &bytes))
        .transpose()
}

fn install_checked(dir: &Path, active: &Rules) -> Result<Rules, String> {
    let bytes = read(&dir.join(FEED), MAX_ENVELOPE)?.ok_or("missing local providers.feed.json")?;
    // A separate lock survives replacement of the cache inode. Hold it across
    // the version check and rename so two daemons cannot roll back each other.
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("providers.cache.lock"))
        .map_err(|err| err.to_string())?;
    lock.lock().map_err(|err| err.to_string())?;
    let (version, rules) = verify(dir, &bytes)?;
    // If the cache disappeared, the daemon still knows the active version.
    // Validate the entire candidate before replacing any durable data.
    let next = active.updated(
        &dir.join("providers.toml"),
        Ok(Some((version, rules.clone()))),
    )?;
    if let Some((current, active)) = load(dir)? {
        if version == current && rules == active {
            return Ok(next);
        }
        if version <= current {
            return Err("expected a newer rule version".into());
        }
    }
    let mut staged = tempfile::NamedTempFile::new_in(dir).map_err(|err| err.to_string())?;
    staged
        .write_all(&bytes)
        .and_then(|()| staged.as_file().sync_all())
        .map_err(|err| err.to_string())?;
    staged
        .persist(dir.join(CACHE))
        .map_err(|err| err.to_string())?;
    Ok(next)
}

pub(super) fn cached() -> Result<Option<(u64, String)>, String> {
    load(&daedalus_proto::default_config_file_path().with_file_name("."))
}

pub(super) fn fetch(active: &Rules) -> Result<Rules, String> {
    install_checked(
        &daedalus_proto::default_config_file_path().with_file_name("."),
        active,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn install(dir: &Path) -> Result<u64, String> {
        let active = Rules::startup(&dir.join("providers.toml"), load(dir));
        Ok(install_checked(dir, &active)?.signed_version().unwrap())
    }

    #[test]
    fn detector_rule_version_fixture_and_offline_restart() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let feed = include_str!("../../../../scripts/tests/fixtures/providers.feed.json");
        let pin = include_str!("../../../../scripts/tests/fixtures/providers.pub");
        assert_eq!(load(dir).unwrap(), None);
        fs::write(dir.join(FEED), feed).unwrap();
        assert_eq!(install(dir).unwrap_err(), "missing providers.pub");
        fs::write(dir.join(PIN), pin).unwrap();
        assert_eq!(install(dir), Ok(7));
        assert_eq!(install(dir), Ok(7));
        fs::remove_file(dir.join(FEED)).unwrap();
        assert!(install(dir).is_err());
        let (version, text) = load(dir).unwrap().unwrap();
        assert_eq!(version, 7);
        assert!(text.contains("Approve deployment?"));
        fs::write(dir.join(CACHE), feed.replace("demo", "other")).unwrap();
        assert_eq!(load(dir).unwrap_err(), "invalid rule signature");
    }

    #[test]
    fn detector_rule_version_rejected_updates_preserve_cache() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let secret = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(secret.as_ref()).unwrap();
        fs::write(
            dir.join(PIN),
            BASE64_STANDARD.encode(key.public_key().as_ref()),
        )
        .unwrap();
        let sign = |version, rules: &str| {
            let signature = key.sign(&message(version, rules));
            serde_json::json!({
                "version": version, "rules": rules,
                "signature": BASE64_STANDARD.encode(signature.as_ref())
            })
            .to_string()
        };
        let rules = "[[provider]]\ncommand = ['demo']\nprompts = ['ok?']";
        let original = sign(3, rules);
        fs::write(dir.join(FEED), &original).unwrap();
        assert_eq!(install(dir), Ok(3));
        for candidate in [
            sign(0, rules),
            sign(2, rules),
            sign(3, &rules.replace("demo", "other")),
            sign(4, "provider = []"),
            sign(4, "invalid"),
            sign(4, &format!("{rules}\n#{}", "a".repeat(65536))),
            sign(4, rules).replace("demo", "other"),
            original.replace("\"version\":3", "\"version\":4"),
            "{".into(),
            " ".repeat(MAX_ENVELOPE as usize + 1) + &sign(4, rules),
        ] {
            fs::write(dir.join(FEED), candidate).unwrap();
            assert!(install(dir).is_err());
            assert_eq!(fs::read_to_string(dir.join(CACHE)).unwrap(), original);
        }
        fs::write(dir.join(FEED), sign(4, rules)).unwrap();
        assert_eq!(install(dir), Ok(4));
        assert_eq!(load(dir).unwrap(), Some((4, rules.into())));

        let path = dir.join("providers.toml");
        let active = Rules::startup(&path, load(dir));
        fs::remove_file(dir.join(CACHE)).unwrap();
        for candidate in [sign(3, rules), sign(4, &rules.replace("ok?", "OK?"))] {
            fs::write(dir.join(FEED), candidate).unwrap();
            assert!(install_checked(dir, &active).is_err());
            assert_eq!(load(dir).unwrap(), None);
        }
        fs::write(&path, "broken").unwrap();
        fs::write(dir.join(FEED), sign(5, rules)).unwrap();
        assert!(install_checked(dir, &active).is_err());
        assert_eq!(load(dir).unwrap(), None);
        fs::remove_file(path).unwrap();
        fs::write(dir.join(FEED), sign(4, rules)).unwrap();
        assert_eq!(
            install_checked(dir, &active).unwrap().signed_version(),
            Some(4)
        );
        assert_eq!(load(dir).unwrap(), Some((4, rules.into())));
    }
}
