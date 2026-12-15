use super::{State, invalid, now_ms, require_text};
use daedalus_proto::agent_bus::{EventKind, PERSON, Reply};
use daedalus_proto::agent_team::{
    AgentClient, AgentRequest, Permissions, Place, RoleRow, Team, validate_rows,
};
use daedalus_proto::{PaneId, ProtoError};
use uuid::Uuid;

const REASON_LIMIT: usize = 512;

/// A change to the team record, made by the daemon on behalf of the person or a started agent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TeamOp {
    /// A team starts. Refused while one is running.
    Begin(Team),
    /// A started agent joined: records its role, permissions and branch, and puts it on the team.
    Joined {
        name: String,
        role: String,
        permissions: Permissions,
        branch: Option<String>,
    },
    /// Looks up one waiting request.
    Request(Uuid),
    /// The person started the agent a request asked for.
    RequestStarted { request: Uuid, name: String },
    /// Deliver only to the same parent that requested the helper.
    HelperReport {
        parent: PaneId,
        to: String,
        text: String,
    },
    /// The person declined a request.
    Decline {
        request: Uuid,
        reason: Option<String>,
    },
    /// The team stops: pending requests go and the record is cleared.
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TeamOpReply {
    Done,
    Request(AgentRequest),
    Started(Option<PaneId>),
    Ended(Option<Team>),
}

impl State {
    /// Applies `op`. The bool says whether the state changed and must be saved.
    pub(in crate::agent_bus) fn team_write(
        &mut self,
        op: TeamOp,
        panes: &super::PaneAvailability,
    ) -> Result<(TeamOpReply, bool), ProtoError> {
        match op {
            TeamOp::Begin(team) => {
                if self.team.is_some() {
                    return Err(invalid("A team is already running in this workspace."));
                }
                self.agent_requests.clear();
                self.request_parents.clear();
                self.team = Some(team);
                Ok((TeamOpReply::Done, true))
            }
            TeamOp::Joined {
                name,
                role,
                permissions,
                branch,
            } => {
                self.participant(&name)?;
                let profile = self.profiles.entry(name.clone()).or_default();
                profile.role = Some(role);
                profile.auto_approve = permissions == Permissions::AutoApprove;
                profile.branch = branch;
                if let Some(team) = &mut self.team
                    && !team.members.contains(&name)
                {
                    team.members.push(name.clone());
                }
                self.plans.add_to_team(&name);
                Ok((TeamOpReply::Done, true))
            }
            TeamOp::Request(id) => self
                .agent_requests
                .iter()
                .find(|request| request.id == id)
                .cloned()
                .map(|request| (TeamOpReply::Request(request), false))
                .ok_or_else(missing_request),
            TeamOp::RequestStarted { request, name } => {
                let parent = self.request_parents.remove(&request);
                let request = self.take_request(request)?;
                let team = self
                    .team
                    .as_mut()
                    .ok_or_else(|| invalid("No team is running."))?;
                team.extra_used = team.extra_used.saturating_add(1);
                self.record(EventKind::AgentRequestStarted {
                    request: request.id,
                    name: name.clone(),
                })?;
                self.tell_requester(&request, format!("Started {name} for your request."))?;
                Ok((TeamOpReply::Started(parent), true))
            }
            TeamOp::HelperReport { parent, to, text } => {
                if self.participants.get(&to) != Some(&parent) || !panes.online.contains(&parent) {
                    return Ok((TeamOpReply::Done, false));
                }
                self.record(EventKind::Message {
                    from: PERSON.into(),
                    to,
                    text,
                })?;
                self.helper_recipients.insert(self.sequence, parent);
                Ok((TeamOpReply::Done, true))
            }
            TeamOp::Decline { request, reason } => {
                self.request_parents.remove(&request);
                let request = self.take_request(request)?;
                let mut text = format!("Your request for {} was declined.", request.role);
                if let Some(reason) = reason.map(|reason| reason.trim().to_owned())
                    && !reason.is_empty()
                {
                    require_text("Reason", &reason, REASON_LIMIT)?;
                    text.push_str(&format!(" Reason: {reason}"));
                }
                self.record(EventKind::AgentRequestDeclined {
                    request: request.id,
                    role: request.role.clone(),
                })?;
                self.tell_requester(&request, text)?;
                Ok((TeamOpReply::Done, true))
            }
            TeamOp::End => {
                let changed = self.team.is_some() || !self.agent_requests.is_empty();
                self.agent_requests.clear();
                self.request_parents.clear();
                Ok((TeamOpReply::Ended(self.team.take()), changed))
            }
        }
    }

    /// An agent asks the person for another agent, within the team's allowance.
    pub(super) fn request_agent(
        &mut self,
        from: String,
        role: String,
        client: AgentClient,
        model: Option<String>,
        reason: String,
    ) -> Result<Reply, ProtoError> {
        let Some(team) = &self.team else {
            return Err(invalid(
                "No team is running, so there is no allowance for extra agents.",
            ));
        };
        match self.lead() {
            Some(lead) if lead == from => {}
            Some(lead) => {
                return Err(invalid(format!(
                    "Only the lead ({lead}) can request agents."
                )));
            }
            None => return Err(invalid("This team has no lead to request agents.")),
        }
        let model = model
            .map(|model| model.trim().to_owned())
            .filter(|model| !model.is_empty());
        validate_rows(&[RoleRow {
            role: role.clone(),
            client,
            model: model.clone(),
            count: 1,
            place: Place::Shared,
            permissions: Permissions::ClientDefault,
            orchestrator: false,
        }])
        .map_err(invalid)?;
        require_text("Reason", &reason, REASON_LIMIT)?;
        // The person reads the reason in `agent team requests` before starting the agent, so
        // nothing in it may move the cursor or hide the rest of the line.
        if reason.chars().any(char::is_control) {
            return Err(invalid(
                "A reason is one line of text, without control characters.",
            ));
        }
        let allowed = usize::from(team.extra_agents);
        let used = usize::from(team.extra_used) + self.agent_requests.len();
        if used >= allowed {
            return Err(invalid(match allowed {
                0 => "This team has no allowance for extra agents. Ask the person instead."
                    .to_owned(),
                1 => format!(
                    "This team may request 1 extra agent and {used} is started or waiting. Ask the person instead."
                ),
                _ => format!(
                    "This team may request {allowed} extra agents and {used} are started or waiting. Ask the person instead."
                ),
            }));
        }
        let request = AgentRequest {
            id: Uuid::new_v4(),
            from,
            role,
            client,
            model,
            reason,
            requested_at_ms: now_ms(),
        };
        self.request_parents
            .insert(request.id, self.participant(&request.from)?);
        self.agent_requests.push(request.clone());
        self.record(EventKind::AgentRequested { request })?;
        Ok(self.updated())
    }

    fn take_request(&mut self, id: Uuid) -> Result<AgentRequest, ProtoError> {
        let index = self
            .agent_requests
            .iter()
            .position(|request| request.id == id)
            .ok_or_else(missing_request)?;
        Ok(self.agent_requests.remove(index))
    }

    /// Tells the current lead what the person decided, or the requester when the board has no
    /// lead. The message nudges them.
    fn tell_requester(&mut self, request: &AgentRequest, text: String) -> Result<(), ProtoError> {
        let to = [self.lead(), Some(request.from.clone())]
            .into_iter()
            .flatten()
            .find(|name| self.participants.contains_key(name));
        if let Some(to) = to {
            self.record(EventKind::Message {
                from: PERSON.into(),
                to,
                text,
            })?;
        }
        Ok(())
    }

    /// Drops `name` from the team record when it leaves the board.
    pub(super) fn forget_team_member(&mut self, name: &str) {
        if let Some(team) = &mut self.team {
            team.members.retain(|member| member != name);
        }
    }
}

fn missing_request() -> ProtoError {
    invalid("That request is no longer waiting.")
}
