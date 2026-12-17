use super::{DaedalusApp, Machines, PRIMARY, same_endpoint};
use daedalus_proto::hosts::{HostBook, HostEdit, SavedLauncher, TemporaryProfile};
use daedalus_ui::machines::MachineEndpoint;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use uuid::Uuid;

impl Machines {
    pub(crate) fn add_temporary(&mut self, spec: &str) -> Result<(), String> {
        let profile = TemporaryProfile::register(spec)?;
        let name = profile.name.to_lowercase();
        if self
            .book
            .hosts
            .iter()
            .any(|h| h.name.to_lowercase() == name)
            || self
                .book
                .launchers
                .iter()
                .any(|h| h.name.to_lowercase() == name)
            || self.temporary.iter().any(|h| h.name.to_lowercase() == name)
        {
            return Err("Duplicate temporary machine name".into());
        }
        self.temporary.push(profile);
        Ok(())
    }

    fn check_temporary_names(&self, book: &HostBook) -> Result<(), String> {
        if self.temporary.iter().any(|t| {
            book.hosts
                .iter()
                .any(|h| h.name.to_lowercase() == t.name.to_lowercase() || h.id == t.id())
                || book
                    .launchers
                    .iter()
                    .any(|h| h.name.to_lowercase() == t.name.to_lowercase() || h.id == t.id())
        }) {
            return Err("A saved machine conflicts with a temporary profile.".into());
        }
        Ok(())
    }

    pub(crate) fn package_host(
        &self,
        id: Uuid,
    ) -> Result<daedalus_proto::hosts::SavedHost, String> {
        let book = HostBook::load(&self.profile)?;
        let host = book
            .hosts
            .into_iter()
            .find(|h| h.id == id && h.enabled && self.book.hosts.contains(h))
            .ok_or("Saved machine changed. Review again.")?;
        self.endpoint(id)?;
        Ok(host)
    }
    pub(super) fn temporary(&self, id: Uuid) -> Option<&TemporaryProfile> {
        self.temporary.iter().find(|h| h.id() == id)
    }

    pub(crate) fn available_launchers(&self) -> impl Iterator<Item = &SavedLauncher> {
        self.book
            .launchers
            .iter()
            .filter(|h| !self.launched.contains_key(&h.id))
    }

    pub(super) fn endpoint(&self, id: Uuid) -> Result<MachineEndpoint, String> {
        if id == PRIMARY {
            return Ok(MachineEndpoint {
                id,
                endpoint: self.primary.socket_path.clone(),
                token: self.primary.auth_token.clone(),
            });
        }
        let (endpoint, token_env) =
            if let Some(profile) = self.temporary(id).or_else(|| self.launched.get(&id)) {
                (profile.endpoint(), &profile.token_env)
            } else {
                let host = self
                    .book
                    .hosts
                    .iter()
                    .find(|h| h.id == id)
                    .ok_or("Unknown machine")?;
                (host.endpoint.clone().into(), &host.token_env)
            };
        let token = token_env
            .as_ref()
            .map(|name| {
                self.tokens
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("Set {name} and restart Daedalus."))
            })
            .transpose()?;
        Ok(MachineEndpoint {
            id,
            endpoint,
            token,
        })
    }
    pub(super) fn name(&self, id: Uuid) -> String {
        if id == PRIMARY {
            let path = self.primary.socket_path.to_string_lossy();
            return if path.starts_with("ssh://") || path.starts_with("tcp://") {
                "Primary"
            } else {
                "Local"
            }
            .into();
        }
        if let Some(profile) = self.temporary(id).or_else(|| self.launched.get(&id)) {
            return profile.name.clone();
        }
        self.book
            .hosts
            .iter()
            .find(|host| host.id == id)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "Removed machine".into())
    }
    pub(super) fn enabled(&self, id: Uuid) -> bool {
        id == PRIMARY
            || self.temporary(id).is_some()
            || self.launched.contains_key(&id)
            || self.book.hosts.iter().any(|h| h.id == id && h.enabled)
    }
}

impl DaedalusApp {
    pub(crate) fn ssh_config_path(&self) -> Option<PathBuf> {
        std::env::home_dir().map(|home| home.join(".ssh/config"))
    }

    /// Never change the target behind a live bridge, even if an external editor
    /// reuses a saved UUID. Defer the catalog until the user switches back.
    pub(crate) fn reload_machines(&mut self) -> bool {
        let m = &mut self.machines;
        m.reload_at = Instant::now() + Duration::from_secs(5);
        let book = match HostBook::load(&m.profile) {
            Ok(book) => book,
            Err(error) => {
                m.read_error = Some(error);
                return false;
            }
        };
        if let Err(error) = m.check_temporary_names(&book) {
            m.read_error = Some(error);
            return false;
        }
        m.read_error = None;
        if book == m.book {
            return false;
        }
        // Revoke a changed launcher before a reconnect can use its old authorization.
        if m.launched.contains_key(&m.active) && !same_endpoint(m.active, &m.book, &book) {
            self.choose_machine(PRIMARY, None, None, None);
            self.show_toast("Launcher changed. Review it before connecting again.", true);
            return true;
        }
        if let Some(active) = m.book.hosts.iter().find(|h| h.id == m.active)
            && !book.hosts.iter().any(|h| {
                h.id == active.id
                    && h.enabled
                    && h.endpoint == active.endpoint
                    && h.token_env == active.token_env
            })
        {
            m.read_error =
                Some("Active host changed. Switch to primary to reload machines.".into());
            return false;
        }
        self.apply_machines(book);
        true
    }

    pub(crate) fn connect_launcher(&mut self, reviewed: &SavedLauncher) -> Result<(), String> {
        let id = reviewed.id;
        let m = &mut self.machines;
        if !m.available_launchers().any(|h| h == reviewed) || HostBook::load(&m.profile)? != m.book
        {
            return Err("Launcher changed. Review it again.".into());
        }
        m.launched.insert(id, reviewed.register(&m.profile)?);
        if let Err(message) = m.endpoint(id) {
            m.launched.remove(&id);
            return Err(message);
        }
        self.choose_machine(id, None, None, None);
        if self.machines.active != id {
            self.machines.launched.remove(&id);
            return Err("Could not open launcher. Review it again.".into());
        }
        Ok(())
    }

    pub(crate) fn edit_machine(&mut self, edit: HostEdit) -> Result<(), String> {
        let active = self.machines.active;
        if matches!(
            &edit,
            HostEdit::Remove { id }
                | HostEdit::Enable { id, enabled: false }
                | HostEdit::TokenVariable { id, .. } if *id == active
        ) {
            return Err(
                "Switch machines before removing, disabling or changing credentials for this host."
                    .into(),
            );
        }
        let book = HostBook::edit_checked(
            &self.machines.profile,
            edit,
            Some(&self.machines.book),
            |book| {
                if self.machines.launched.contains_key(&active)
                    && !same_endpoint(active, &self.machines.book, book)
                {
                    return Err("Close the launcher before editing it.".into());
                }
                self.machines.check_temporary_names(book)
            },
        )?;
        self.apply_machines(book);
        Ok(())
    }
}
