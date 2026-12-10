use super::state::State;
use daedalus_proto::agent_bus::agent_client_label;

/// Who is on the board, as far as a brief needs to know.
pub(crate) struct Roster {
    pub lead: Option<String>,
    pub members: Vec<RosterMember>,
    pub goal: Option<String>,
    /// How many more agents the lead may ask the person for. The lead's brief says so when above 0.
    pub extra_agents: u8,
}

pub(crate) struct RosterMember {
    pub name: String,
    pub client: Option<String>,
    pub model: Option<String>,
}

impl Roster {
    fn member(&self, name: &str) -> Option<&RosterMember> {
        self.members.iter().find(|member| member.name == name)
    }
}

/// The text that tells a newly joined agent who it is, who leads, and how to work the board.
pub(super) fn brief(state: &State, name: &str) -> String {
    let roster = Roster {
        lead: state.lead(),
        members: state
            .names()
            .map(|member| {
                let profile = state.profile(member);
                RosterMember {
                    name: member.to_owned(),
                    client: profile.and_then(|profile| profile.client.clone()),
                    model: profile.and_then(|profile| profile.model.clone()),
                }
            })
            .collect(),
        goal: state.goal().map(str::to_owned),
        extra_agents: 0,
    };
    brief_for(&roster, name)
}

/// The brief for `name` on the team `roster` describes.
pub(crate) fn brief_for(roster: &Roster, name: &str) -> String {
    let lead = roster.lead.as_deref();
    let lead_line = match lead {
        Some(lead) if lead == name => "Lead: you.".to_owned(),
        Some(lead) => format!("Lead: {}.", describe(roster, lead, true)),
        None => "Lead: none yet.".to_owned(),
    };
    let team: Vec<_> = roster
        .members
        .iter()
        .filter(|member| member.name != name && Some(member.name.as_str()) != lead)
        .map(|member| describe(roster, &member.name, false))
        .collect();
    let team_line = if team.is_empty() {
        "Team: nobody else yet.".to_owned()
    } else {
        format!("Team: {}.", team.join(", "))
    };
    let goal_line = roster
        .goal
        .as_deref()
        .map(|goal| format!(" Goal: {}.", crate::agent_nudge::quote(goal)))
        .unwrap_or_default();
    let request_line = if lead == Some(name) && roster.extra_agents > 0 {
        format!(
            " You may ask the person for up to {} more agents: dae request-agent --role ROLE \
             --client claude|codex|agy --reason \"why\".",
            roster.extra_agents
        )
    } else {
        String::new()
    };
    let report_model = if roster
        .member(name)
        .is_some_and(|member| member.model.is_some())
    {
        ""
    } else {
        " Report your model: dae join --model \"<model>\"."
    };
    format!(
        "[daedalus] You are {name} on this workspace's Agent Board. {lead_line} {team_line}{goal_line} \
         Message anyone with: dae ask NAME \"your message\". Use dae ask team to message \
         everyone, and dae ask person to ask the person. Everything is visible to the person. \
         Tasks come from the lead or the person. Commands: dae next, dae done \"summary\", \
         dae blocked \"why\", dae inbox, dae team.{request_line}{report_model}\nStart with: dae next"
    )
}

/// `name (Claude · Opus 5.5)`, `name (Codex)`, or just `name` when the client is unknown.
/// The brief is typed into a terminal, so the free-text model is made shell-quotable.
fn describe(roster: &Roster, name: &str, with_model: bool) -> String {
    let member = roster.member(name);
    let client = member.and_then(|member| member.client.as_deref());
    let model = member
        .and_then(|member| member.model.as_deref())
        .filter(|_| with_model)
        .map(crate::agent_nudge::shell_quotable);
    match (client, model) {
        (Some(client), Some(model)) => format!("{name} ({} · {model})", agent_client_label(client)),
        (Some(client), None) => format!("{name} ({})", agent_client_label(client)),
        (None, Some(model)) => format!("{name} ({model})"),
        (None, None) => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_bus::PaneAvailability;
    use daedalus_proto::PaneId;
    use daedalus_proto::agent_bus::Request;

    #[test]
    fn the_brief_has_no_backtick_or_dollar_sign() {
        let (lead, builder) = (PaneId::new(), PaneId::new());
        let panes = PaneAvailability {
            online: [lead, builder].into(),
            ..Default::default()
        };
        let mut state = State::default();
        for (name, pane, model) in [
            ("lead", lead, Some("Opus `id` $(whoami)\\ \"x\"!")),
            ("builder", builder, None),
        ] {
            let join = Request::Join {
                name: name.into(),
                pane,
                model: model.map(str::to_owned),
                client: Some("claude".into()),
                deliver_brief: true,
            };
            state.write(join, &panes).unwrap();
        }
        state
            .write(
                Request::SelectOrchestrator {
                    name: "lead".into(),
                },
                &panes,
            )
            .unwrap();
        for name in ["lead", "builder"] {
            let text = brief(&state, name);
            assert!(!text.contains('`') && !text.contains('$'), "{text}");
            assert!(!text.contains('\\') && !text.contains('!'), "{text}");
        }
        let builder = brief(&state, "builder");
        assert!(
            builder.contains(
                "Message anyone with: dae ask NAME \"your message\". Use dae ask team to message \
                 everyone, and dae ask person to ask the person. Everything is visible to the person."
            ),
            "{builder}"
        );
        assert!(brief(&state, "builder").contains("lead (Claude · Opus id (whoami) 'x')"));
    }

    fn member(name: &str, client: Option<&str>, model: Option<&str>) -> RosterMember {
        RosterMember {
            name: name.into(),
            client: client.map(str::to_owned),
            model: model.map(str::to_owned),
        }
    }

    fn team_roster(extra_agents: u8) -> Roster {
        Roster {
            lead: Some("lead".into()),
            members: vec![
                member("lead", Some("claude"), Some("opus")),
                member("builder-1", Some("claude"), None),
                member("reviewer", Some("codex"), None),
            ],
            goal: Some("Fix \"drag\" $(x)".into()),
            extra_agents,
        }
    }

    #[test]
    fn a_team_brief_names_the_planned_team_lead_and_goal() {
        let text = brief_for(&team_roster(0), "builder-1");
        assert!(text.contains("You are builder-1"), "{text}");
        assert!(text.contains("Lead: lead (Claude · opus)."), "{text}");
        assert!(text.contains("reviewer (Codex)"), "{text}");
        assert!(text.contains("Goal: \"Fix 'drag' (x)\"."), "{text}");
        assert!(!text.contains('$') && !text.contains('`'), "{text}");
    }

    #[test]
    fn only_the_lead_hears_about_asking_for_more_agents_and_only_with_an_allowance() {
        let hint = "dae request-agent --role ROLE --client claude|codex|agy --reason \"why\"";
        let lead = brief_for(&team_roster(2), "lead");
        assert!(
            lead.contains("You may ask the person for up to 2 more agents:"),
            "{lead}"
        );
        assert!(lead.contains(hint), "{lead}");
        assert!(
            !lead.contains('$') && !lead.contains('`') && !lead.contains('—'),
            "{lead}"
        );
        assert!(!brief_for(&team_roster(2), "builder-1").contains("request-agent"));
        assert!(!brief_for(&team_roster(0), "lead").contains("request-agent"));
    }
}
