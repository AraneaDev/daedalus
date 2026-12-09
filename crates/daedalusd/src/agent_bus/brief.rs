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
         Message anyone with `dae ask NAME \"...\"`; everything is visible to the person. \
         Tasks come from the lead or the person. Commands: dae next, dae done \"summary\", \
         dae blocked \"why\", dae inbox, dae team.{report_model}\nStart with: dae next"
    )
}

/// `name (Claude · Opus 5.5)`, `name (Codex)`, or just `name` when the client is unknown.
fn describe(state: &State, name: &str, with_model: bool) -> String {
    let profile = state.profile(name);
    let client = profile.and_then(|profile| profile.client.as_deref());
    let model = profile
        .and_then(|profile| profile.model.as_deref())
        .filter(|_| with_model);
    match (client, model) {
        (Some(client), Some(model)) => format!("{name} ({} · {model})", agent_client_label(client)),
        (Some(client), None) => format!("{name} ({})", agent_client_label(client)),
        (None, Some(model)) => format!("{name} ({model})"),
        (None, None) => name.to_owned(),
    }
}
