use super::state::State;
use daedalus_proto::agent_bus::agent_client_label;

/// The text that tells a newly joined agent who it is, who leads, and how to work the board.
pub(super) fn brief(state: &State, name: &str) -> String {
    let lead = state.lead();
    let lead_line = match lead.as_deref() {
        Some(lead) if lead == name => "Lead: you.".to_owned(),
        Some(lead) => format!("Lead: {}.", describe(state, lead, true)),
        None => "Lead: none yet.".to_owned(),
    };
    let team: Vec<_> = state
        .names()
        .filter(|member| *member != name && Some(*member) != lead.as_deref())
        .map(|member| describe(state, member, false))
        .collect();
    let team_line = if team.is_empty() {
        "Team: nobody else yet.".to_owned()
    } else {
        format!("Team: {}.", team.join(", "))
    };
    let report_model = if state
        .profile(name)
        .is_some_and(|profile| profile.model.is_some())
    {
        ""
    } else {
        " Report your model: dae join --model \"<model>\"."
    };
    format!(
        "[daedalus] You are {name} on this workspace's Agent Board. {lead_line} {team_line} \
         Message anyone with: dae ask NAME \"your message\". Everything is visible to the person. \
         Tasks come from the lead or the person. Commands: dae next, dae done \"summary\", \
         dae blocked \"why\", dae inbox, dae team.{report_model}\nStart with: dae next"
    )
}

/// `name (Claude · Opus 5.5)`, `name (Codex)`, or just `name` when the client is unknown.
/// The brief is typed into a terminal, so the free-text model is made shell-quotable.
fn describe(state: &State, name: &str, with_model: bool) -> String {
    let profile = state.profile(name);
    let client = profile.and_then(|profile| profile.client.as_deref());
    let model = profile
        .and_then(|profile| profile.model.as_deref())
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
        assert!(brief(&state, "builder").contains("dae ask NAME"));
        assert!(brief(&state, "builder").contains("lead (Claude · Opus id (whoami) 'x')"));
    }
}
