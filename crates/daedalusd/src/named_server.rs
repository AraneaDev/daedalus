use daedalus_proto::NamedServer;
use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use uuid::Uuid;

/// Hold the namespace until graceful shutdown and listener cleanup have finished.
pub(crate) struct Instance {
    _lock: File,
    stop: PathBuf,
}

impl Instance {
    pub(crate) fn acquire(server: &NamedServer, launch: Option<Uuid>) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let uid = nix::unistd::Uid::effective().as_raw();
            daedalusd::server::runtime_directory::prepare(
                &daedalus_proto::default_runtime_dir(),
                uid,
            )?;
            daedalusd::server::runtime_directory::prepare(&server.runtime_dir(), uid)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(server.runtime_dir())?;
        server.check_runtime()?;
        let lock = server.acquire_instance_lock()?;
        let id = launch.unwrap_or_else(Uuid::new_v4);
        let mut instance = tempfile::NamedTempFile::new_in(server.runtime_dir())?;
        write!(instance, "{id}")?;
        instance.persist(server.runtime_dir().join("instance"))?;
        if !server.token_path().try_exists()? {
            let mut file = tempfile::NamedTempFile::new_in(server.runtime_dir())?;
            write!(file, "{}", Uuid::new_v4())?;
            file.persist_noclobber(server.token_path())?;
        }
        Ok(Self {
            _lock: lock,
            stop: server.stop_path(id),
        })
    }

    pub(crate) async fn wait(&self) {
        while !self.stop.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let _ = std::fs::remove_file(&self.stop);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};

    #[test]
    fn stopped_server_delete() {
        // Only a subprocess gets temporary XDG roots, even with parallel tests.
        use std::os::unix::fs::MetadataExt;
        let temp = std::env::temp_dir();
        let owner = temp.metadata().unwrap().uid();
        let dir = if owner == 0 || owner == nix::unistd::geteuid().as_raw() {
            tempfile::tempdir().unwrap()
        } else {
            // Startup rejects an untrusted owner in the runtime ancestry.
            tempfile::tempdir_in(".").unwrap()
        };
        let root = dir.path().canonicalize().unwrap();
        for name in ["runtime", "state"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "named_server::tests::isolated_lifecycle",
                "--ignored",
            ])
            .env("XDG_RUNTIME_DIR", root.join("runtime"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("DAEDALUS_TEST_LIFECYCLE", &root)
            .output()
            .unwrap();
        assert!(
            output.status.success() && root.join("done").exists(),
            "{output:?}"
        );
    }

    #[test]
    #[ignore = "spawned only inside a temporary XDG sandbox"]
    fn isolated_lifecycle() {
        let Some(root) = std::env::var_os("DAEDALUS_TEST_LIFECYCLE").map(PathBuf::from) else {
            return;
        };
        let blue = NamedServer::new("blue").unwrap();
        assert_eq!(
            blue.runtime_dir(),
            root.join("runtime/daedalus/server-blue")
        );
        assert_eq!(
            blue.state_file_path(),
            root.join("state/daedalus/server-blue/state.json")
        );
        assert!(NamedServer::new("default").is_err());
        assert!(blue.delete_stopped("", "").is_err());
        let red = NamedServer::new("red").unwrap();
        let other = Instance::acquire(&red, None).unwrap();
        let first = Instance::acquire(&blue, None).unwrap();
        assert!(blue.preview().unwrap().running);
        assert!(blue.delete_stopped("", "").is_err());
        let state = blue.state_file_path();
        let parent = state.parent().unwrap();
        fs::create_dir_all(parent).unwrap();
        let lock = File::create_new(parent.join(".daedalus-daemon.lock")).unwrap();
        let unrelated = parent.join("README");
        let checkout = root.join("checkout");
        fs::write(&unrelated, b"mine").unwrap();
        fs::write(&checkout, b"mine").unwrap();
        let saved = serde_json::json!({"version":1,"workspaces":[{"root_dir":checkout}]});
        fs::write(&state, saved.to_string()).unwrap();
        drop(first);
        let preview = blue.preview().unwrap();
        assert!(!preview.running);
        assert_eq!(NamedServer::inventory().unwrap().len(), 2);
        assert!(
            blue.delete_stopped("another machine", &preview.digest)
                .is_err()
        );
        let restart = Instance::acquire(&blue, None).unwrap();
        assert!(
            blue.delete_stopped(&preview.machine, &preview.digest)
                .is_err()
        );
        drop(restart);
        assert!(
            blue.delete_stopped(&preview.machine, &preview.digest)
                .is_err()
        );
        let preview = blue.preview().unwrap();
        lock.try_lock().unwrap();
        assert!(
            blue.delete_stopped(&preview.machine, &preview.digest)
                .is_err()
        );
        drop(lock);
        fs::write(&state, br#"{"version":1,"workspaces":[]}"#).unwrap();
        assert!(
            blue.delete_stopped(&preview.machine, &preview.digest)
                .is_err()
        );
        fs::remove_file(&state).unwrap();
        symlink(&checkout, &state).unwrap();
        assert!(blue.preview().is_err());
        let inventory = NamedServer::inventory().unwrap();
        assert_eq!(inventory.len(), 1);
        assert_eq!(inventory[0].name, "red");
        fs::remove_file(&state).unwrap();
        fs::write(&state, saved.to_string()).unwrap();
        let layouts = parent.join("state.json.layouts");
        let workbench = parent.join("workbench");
        let bus = parent.join("agent-bus");
        let id = "abcdefab-cdef-abcd-efab-cdefabcdefab";
        let mut backups = Vec::new();
        for (folder, canonical, contents) in [
            (
                &layouts,
                "1",
                r#"{"version":1,"workspaces":[],"project_order":[]}"#,
            ),
            (&workbench, id, r#"{"revision":1,"document":{}}"#),
            (&bus, id, r#"{"events":[],"participants":{}}"#),
        ] {
            fs::create_dir(folder).unwrap();
            fs::write(folder.join(format!("{canonical}.json")), contents).unwrap();
            let aliases = if canonical == "1" {
                vec!["01".to_string(), "+1".to_string()]
            } else {
                vec![id.to_uppercase(), id.replace('-', ""), format!("{{{id}}}")]
            };
            for alias in aliases {
                let path = folder.join(format!("{alias}.json"));
                // Case-insensitive filesystems may alias the canonical entry.
                if !path.exists() {
                    fs::write(&path, contents).unwrap();
                    backups.push((path, contents));
                }
            }
        }
        let before = blue.preview().unwrap();
        let owner_lock = File::options()
            .read(true)
            .write(true)
            .open(blue.runtime_dir().join("owner.lock"))
            .unwrap();
        owner_lock.try_lock().unwrap();
        assert!(blue.provision_owner(false).is_err());
        assert!(
            blue.delete_stopped(&before.machine, &before.digest)
                .is_err()
        );
        drop(owner_lock);
        blue.provision_owner(false).unwrap();
        assert!(
            blue.delete_stopped(&before.machine, &before.digest)
                .is_err()
        );
        let before_rotation = blue.preview().unwrap();
        blue.provision_owner(true).unwrap();
        assert!(
            blue.delete_stopped(&before_rotation.machine, &before_rotation.digest)
                .is_err()
        );
        let previous_owner = blue.owner_token().unwrap();
        let preview = blue.preview().unwrap();
        blue.delete_stopped(&preview.machine, &preview.digest)
            .unwrap();
        assert!(!blue.runtime_dir().join("owner.token").exists());
        assert!(blue.provision_owner(false).is_err());
        assert!(!layouts.join("1.json").exists());
        assert!(!workbench.join(format!("{id}.json")).exists());
        assert!(!bus.join(format!("{id}.json")).exists());
        for (path, contents) in backups {
            assert_eq!(fs::read_to_string(path).unwrap(), contents);
        }
        assert!(!state.exists());
        assert!(!blue.token_path().exists());
        assert!(blue.preview().is_err());
        assert_eq!(NamedServer::inventory().unwrap().len(), 1);
        assert!(red.token_path().exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"mine");
        assert_eq!(fs::read(checkout).unwrap(), b"mine");
        drop(other);
        let recreated = Instance::acquire(&blue, None).unwrap();
        blue.provision_owner(false).unwrap();
        assert!(blue.owner_token().unwrap() != previous_owner);
        drop(recreated);
        let preview = blue.preview().unwrap();
        blue.delete_stopped(&preview.machine, &preview.digest)
            .unwrap();
        assert!(!blue.runtime_dir().join("owner.token").exists());
        // A reboot may discard all volatile credentials and locks.
        fs::rename(blue.runtime_dir(), root.join("expired-runtime")).unwrap();
        fs::write(&state, saved.to_string()).unwrap();
        let preview = blue.preview().unwrap();
        assert!(!blue.runtime_dir().exists());
        blue.delete_stopped(&preview.machine, &preview.digest)
            .unwrap();
        assert!(!state.exists());
        assert!(!blue.token_path().exists());
        File::create_new(root.join("done")).unwrap();
    }
}
