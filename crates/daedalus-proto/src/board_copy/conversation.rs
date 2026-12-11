//! The conversation's filters, the box the person writes in and its messages.

use super::*;

/// The conversation's filters and the picker that narrows it to one agent.
pub const FILTER_ALL: &str = "All";
pub const FILTER_MESSAGES: &str = "Messages";
pub const FILTER_RESULTS: &str = "Results";
pub const AGENT_PICKER: &str = "Agent";
pub const EVERYONE: &str = "Everyone";
/// The conversation box and its button.
pub const COMPOSE_PLACEHOLDER: &str = "Message the team or @agent…";
pub const SEND_MESSAGE: &str = "Send message";
/// A result card's buttons; "Follow-up task" is [`FOLLOW_UP_TASK`].
pub const DETAILS: &str = "Details";
pub const COPY_BRIEF: &str = "Copy brief";
/// The conversation's refresh, which reads new events.
pub const CHECK_FOR_NEW_EVENTS: &str = "Check for new events";
pub const CONVERSATION_EMPTY: &str =
    "No messages or results yet. Agents' messages to each other appear here.";
pub const CONVERSATION_LOADING: &str = "Loading activity…";
pub const CONVERSATION_GAP: &str = "Earlier events have expired. Showing retained activity.";
pub const CONVERSATION_NO_MATCH: &str = "No events match these filters.";
pub const CONVERSATION_SHOW_EVERYTHING: &str = "Choose All and Everyone to see every event.";

/// A quiet event line in the conversation: "20:34 · Agent left · docs"; without a
/// time, the event alone. The text loses its hidden characters, as a message does.
pub fn event_line(at_ms: u64, text: &str, utc_offset_minutes: i32) -> String {
    let text = visible(text);
    match clock(at_ms, utc_offset_minutes) {
        Some(time) => format!("{time} · {text}"),
        None => text,
    }
}

/// The toggle beside a folded run: "Show 2 more events" while folded, "Hide 2 events"
/// once open.
pub fn fold_toggle(more: usize, open: bool) -> String {
    let events = if more == 1 { "event" } else { "events" };
    if open {
        format!("Hide {more} {events}")
    } else {
        format!("Show {more} more {events}")
    }
}

/// Who a message typed in the conversation box goes to, and what it says. A leading
/// "@name" addresses that agent; anything else goes to the whole team. `None` when there
/// is nothing to send.
pub fn compose_address(draft: &str) -> Option<(&str, &str)> {
    let draft = draft.trim();
    let (to, text) = match draft.strip_prefix('@') {
        Some(rest) if rest.starts_with(|c: char| !c.is_whitespace()) => {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (&rest[..end], rest[end..].trim())
        }
        _ => (TEAM, draft),
    };
    (!text.is_empty()).then_some((to, text))
}

/// Refuses a message to a name the board does not have.
pub fn unknown_agent(name: &str) -> String {
    format!("No agent named {name} is on the board.")
}

/// Why a draft that is only "@name" sends nothing: it names an agent and says nothing to
/// it. `None` for any other draft.
pub fn bare_mention(draft: &str) -> Option<String> {
    let name = draft.trim().strip_prefix('@')?;
    (!name.is_empty() && !name.contains(char::is_whitespace))
        .then(|| format!("Write a message after @{name} to send it."))
}

/// What the Start dialog says when Start is pressed while an earlier start is still on its
/// way.
pub const START_IN_PROGRESS: &str = "A start is already in progress. Wait for it to finish.";

/// What the conversation box reads as to assistive technology; its placeholder says what
/// to write.
pub const COMPOSE_LABEL: &str = "Message";

/// The Agent picker as it shows: "Agent · Everyone", or "Agent · builder-1".
pub fn agent_picker_label(agent: Option<&str>) -> String {
    format!("{AGENT_PICKER} · {}", agent.unwrap_or(EVERYONE))
}

/// A result card's name: "Completed · builder-1 · Write the patch".
pub fn result_card_label(outcome: Outcome, name: &str, goal: &str) -> String {
    format!("{} · {goal}", result_owner(outcome, name))
}

/// Whose result a card's buttons act on: "Completed · builder-1".
pub fn result_owner(outcome: Outcome, name: &str) -> String {
    format!("{} · {name}", outcome.label())
}
