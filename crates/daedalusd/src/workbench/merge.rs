mod references;

use daedalus_proto::workbench::{
    ConflictChoice, MergeConflict, WidgetAppearance, WorkspaceDocument,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const RUNNER_MODE: &str = "run_in_runner";
const INLINE_OPTIONS: [&str; 2] = ["env", "timeout_seconds"];
const COLLECTION_ORDER: &str = "$order";

pub fn merge_workspace(
    base: &WorkspaceDocument,
    local: &WorkspaceDocument,
    incoming: &WorkspaceDocument,
    resolutions: &BTreeMap<String, ConflictChoice>,
) -> Result<(WorkspaceDocument, Vec<MergeConflict>), serde_json::Error> {
    let mut merge = Merge {
        resolutions,
        conflicts: Vec::new(),
    };
    let value = merge.value(
        "",
        Some(&serde_json::to_value(base)?),
        Some(&serde_json::to_value(local)?),
        Some(&serde_json::to_value(incoming)?),
    );
    let mut document = serde_json::from_value(value.unwrap_or(Value::Null))?;
    merge.references(&mut document, base, local, incoming);
    Ok((document, merge.conflicts))
}

struct Merge<'a> {
    resolutions: &'a BTreeMap<String, ConflictChoice>,
    conflicts: Vec<MergeConflict>,
}

impl Merge<'_> {
    fn side<T: Serialize>(
        &mut self,
        path: String,
        base: Option<&T>,
        local: Option<&T>,
        incoming: Option<&T>,
    ) -> ConflictChoice {
        if let Some(choice) = self.resolutions.get(&path) {
            return *choice;
        }
        let display = |value: Option<&T>| value.and_then(|value| serde_json::to_string(value).ok());
        self.conflicts.push(MergeConflict {
            path,
            base: display(base),
            local: display(local),
            incoming: display(incoming),
        });
        ConflictChoice::Local
    }

    fn value(
        &mut self,
        path: &str,
        base: Option<&Value>,
        local: Option<&Value>,
        incoming: Option<&Value>,
    ) -> Option<Value> {
        if let Some(choice) = shared_choice(base, local, incoming) {
            return match choice {
                ConflictChoice::Local => local.cloned(),
                ConflictChoice::Incoming => incoming.cloned(),
            };
        }
        if let (
            Some(Value::Object(base)),
            Some(Value::Object(local)),
            Some(Value::Object(incoming)),
        ) = (base, local, incoming)
        {
            return Some(Value::Object(self.object(path, base, local, incoming)));
        }
        // Portable definitions omit the default appearance. Restore it for
        // merging so individual edits can combine even across the default.
        if path.ends_with("/display/appearance") {
            let default = serde_json::json!(WidgetAppearance::default());
            if let (Value::Object(base), Value::Object(local), Value::Object(incoming)) = (
                base.unwrap_or(&default),
                local.unwrap_or(&default),
                incoming.unwrap_or(&default),
            ) {
                return Some(Value::Object(self.object(path, base, local, incoming)));
            }
        }
        if let (Some(Value::Array(base)), Some(Value::Array(local)), Some(Value::Array(incoming))) =
            (base, local, incoming)
            && is_id_collection(path)
            && let (Some(base), Some(local), Some(incoming)) = (
                Collection::new(base),
                Collection::new(local),
                Collection::new(incoming),
            )
        {
            return Some(Value::Array(self.collection(path, base, local, incoming)));
        }
        match self.side(path.into(), base, local, incoming) {
            ConflictChoice::Local => local.cloned(),
            ConflictChoice::Incoming => incoming.cloned(),
        }
    }

    fn object(
        &mut self,
        path: &str,
        base: &Map<String, Value>,
        local: &Map<String, Value>,
        incoming: &Map<String, Value>,
    ) -> Map<String, Value> {
        if let (Some(local_kind), Some(incoming_kind), Some(_)) = (
            local.get("kind").and_then(Value::as_str),
            incoming.get("kind").and_then(Value::as_str),
            base.get("kind").and_then(Value::as_str),
        ) && local_kind != incoming_kind
        {
            return self.tagged_variant(path, base, local, incoming);
        }
        let group_execution = command_execution_needs_choice(base, local, incoming);
        let empty_command = Value::Object(Map::new());
        let keys: BTreeSet<_> = base
            .keys()
            .chain(local.keys())
            .chain(incoming.keys())
            .collect();
        let mut merged = keys
            .into_iter()
            .filter_map(|key| {
                // When both sides replace another action kind with a command,
                // merge their new command fields so argv stays independent.
                let base_value = base
                    .get(key)
                    .or_else(|| (group_execution && key == "command").then_some(&empty_command));
                let value = self.value(
                    &child(path, key),
                    base_value,
                    local.get(key),
                    incoming.get(key),
                )?;
                Some((key.clone(), value))
            })
            .collect();
        if group_execution {
            self.command_execution_conflict(path, base, local, incoming, &mut merged);
        }
        merged
    }

    fn command_execution_conflict(
        &mut self,
        path: &str,
        base: &Map<String, Value>,
        local: &Map<String, Value>,
        incoming: &Map<String, Value>,
        merged: &mut Map<String, Value>,
    ) {
        fn context(action: &Map<String, Value>) -> Option<Map<String, Value>> {
            let command = action.get("command")?.as_object()?;
            let mut context = Map::from_iter(INLINE_OPTIONS.into_iter().filter_map(|key| {
                command
                    .get(key)
                    .map(|value| (key.to_owned(), value.clone()))
            }));
            context.insert(
                RUNNER_MODE.into(),
                action
                    .get(RUNNER_MODE)
                    .cloned()
                    .unwrap_or(Value::Bool(false)),
            );
            Some(context)
        }

        let Some(Value::Object(command)) = merged.get_mut("command") else {
            return;
        };
        let (Some(local_context), Some(incoming_context)) = (context(local), context(incoming))
        else {
            return;
        };

        // Once the execution fields need a joint choice, individual conflicts
        // on those fields would let the next preview reach the same invalid state.
        let option_path = child(path, "command");
        let fields = [
            child(path, RUNNER_MODE),
            child(&option_path, "env"),
            child(&option_path, "timeout_seconds"),
        ];
        self.conflicts
            .retain(|conflict| !fields.contains(&conflict.path));
        let mut selected = match self.side(
            child(path, "$execution_context"),
            context(base).as_ref(),
            Some(&local_context),
            Some(&incoming_context),
        ) {
            ConflictChoice::Local => local_context,
            ConflictChoice::Incoming => incoming_context,
        };
        for key in INLINE_OPTIONS {
            if let Some(value) = selected.remove(key) {
                command.insert(key.into(), value);
            } else {
                command.remove(key);
            }
        }
        if selected.remove(RUNNER_MODE) == Some(Value::Bool(true)) {
            merged.insert(RUNNER_MODE.into(), Value::Bool(true));
        } else {
            merged.remove(RUNNER_MODE);
        }
    }

    fn tagged_variant(
        &mut self,
        path: &str,
        base: &Map<String, Value>,
        local: &Map<String, Value>,
        incoming: &Map<String, Value>,
    ) -> Map<String, Value> {
        // An enum tag and its payload must come from the same side. The identity
        // and label of a flattened named source or action can still merge separately.
        const COMMON: [&str; 2] = ["id", "label"];
        fn payload(record: &Map<String, Value>) -> Map<String, Value> {
            record
                .iter()
                .filter(|(key, _)| !COMMON.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        }
        let (base_payload, local_payload, incoming_payload) =
            (payload(base), payload(local), payload(incoming));
        let mut merged = if base_payload == incoming_payload {
            local_payload
        } else if base_payload == local_payload {
            incoming_payload
        } else {
            match self.side(
                child(path, "$variant"),
                Some(&base_payload),
                Some(&local_payload),
                Some(&incoming_payload),
            ) {
                ConflictChoice::Local => local_payload,
                ConflictChoice::Incoming => incoming_payload,
            }
        };
        for key in COMMON {
            if let Some(value) = self.value(
                &child(path, key),
                base.get(key),
                local.get(key),
                incoming.get(key),
            ) {
                merged.insert(key.into(), value);
            }
        }
        merged
    }

    fn collection(
        &mut self,
        path: &str,
        base: Collection<'_>,
        local: Collection<'_>,
        incoming: Collection<'_>,
    ) -> Vec<Value> {
        let common: BTreeSet<_> = base
            .order
            .iter()
            .copied()
            .filter(|id| local.values.contains_key(id) && incoming.values.contains_key(id))
            .collect();
        let common_order = |collection: &Collection<'_>| {
            Value::Array(
                collection
                    .order
                    .iter()
                    .filter(|id| common.contains(*id))
                    .map(|id| Value::String((*id).into()))
                    .collect(),
            )
        };
        let base_order = common_order(&base);
        let local_order = common_order(&local);
        let incoming_order = common_order(&incoming);
        let order = self.value(
            &child(path, COLLECTION_ORDER),
            Some(&base_order),
            Some(&local_order),
            Some(&incoming_order),
        );
        let prefer_incoming =
            order.as_ref() == Some(&incoming_order) && incoming_order != local_order;
        let (first, second) = if prefer_incoming {
            (&incoming, &local)
        } else {
            (&local, &incoming)
        };
        let mut seen = BTreeSet::new();
        let mut values: BTreeMap<_, _> = first
            .order
            .iter()
            .chain(&second.order)
            .chain(&base.order)
            .filter_map(|id| {
                if !seen.insert(*id) {
                    return None;
                }
                let item_path = if *id == COLLECTION_ORDER {
                    // A literal ID cannot claim the ordering path. The escaping
                    // of '~' in child() keeps this additional escape unambiguous.
                    format!("{path}/~2order")
                } else {
                    child(path, id)
                };
                self.value(
                    &item_path,
                    base.values.get(id).copied(),
                    local.values.get(id).copied(),
                    incoming.values.get(id).copied(),
                )
                .map(|value| (*id, value))
            })
            .collect();
        merge_collection_order(&first.order, &second.order, &base.order, &values)
            .into_iter()
            .filter_map(|id| values.remove(id))
            .collect()
    }
}

fn shared_choice(
    base: Option<&Value>,
    local: Option<&Value>,
    incoming: Option<&Value>,
) -> Option<ConflictChoice> {
    if local == incoming || base == incoming {
        Some(ConflictChoice::Local)
    } else if base == local {
        Some(ConflictChoice::Incoming)
    } else {
        None
    }
}

fn command_execution_needs_choice(
    base: &Map<String, Value>,
    local: &Map<String, Value>,
    incoming: &Map<String, Value>,
) -> bool {
    // Use the available choices before applying resolutions so both the list
    // of conflicts and the meaning of a resolution stay stable across previews.
    let can_match = |[base, local, incoming]: [Option<&Value>; 3],
                     condition: fn(&Value) -> bool| match shared_choice(
        base, local, incoming,
    ) {
        Some(ConflictChoice::Local) => local.is_some_and(condition),
        Some(ConflictChoice::Incoming) => incoming.is_some_and(condition),
        None => local.is_some_and(condition) || incoming.is_some_and(condition),
    };
    let records = [base, local, incoming];
    if !can_match(records.map(|record| record.get(RUNNER_MODE)), |value| {
        value.as_bool() == Some(true)
    }) {
        return false;
    }
    let options =
        |key| records.map(|record| record.get("command").and_then(|command| command.get(key)));
    can_match(options("env"), |value| {
        value.as_array().is_some_and(|env| !env.is_empty())
    }) || can_match(options("timeout_seconds"), Value::is_number)
}

fn merge_collection_order<'a>(
    first: &[&'a str],
    second: &[&'a str],
    base: &[&'a str],
    values: &BTreeMap<&str, Value>,
) -> Vec<&'a str> {
    let surviving = |id: &&str| values.contains_key(id);
    let mut order: Vec<_> = first.iter().copied().filter(surviving).collect();
    for side in [second, base] {
        let ordered: BTreeSet<_> = order.iter().copied().collect();
        let mut before = BTreeMap::new();
        let mut additions = Vec::new();
        for id in side.iter().copied().filter(surviving) {
            if ordered.contains(id) {
                if !additions.is_empty() {
                    before.insert(id, std::mem::take(&mut additions));
                }
            } else {
                additions.push(id);
            }
        }
        // Preserve the chosen order of existing entries. An insertion stays
        // before its next surviving neighbor, and an appended entry stays last.
        order = order
            .into_iter()
            .flat_map(|id| before.remove(id).into_iter().flatten().chain([id]))
            .chain(additions)
            .collect();
    }
    order
}

struct Collection<'a> {
    order: Vec<&'a str>,
    values: BTreeMap<&'a str, &'a Value>,
}

impl<'a> Collection<'a> {
    fn new(items: &'a [Value]) -> Option<Self> {
        let mut collection = Self {
            order: Vec::with_capacity(items.len()),
            values: BTreeMap::new(),
        };
        for item in items {
            let id = item.get("id")?.as_str()?;
            collection.order.push(id);
            collection.values.insert(id, item);
        }
        Some(collection)
    }
}

fn is_id_collection(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some("widgets" | "templates" | "assignments" | "sources" | "actions")
    )
}

fn child(path: &str, key: &str) -> String {
    format!("{path}/{}", key.replace('~', "~0").replace('/', "~1"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use daedalus_proto::{Assignment, PaneRole};
    use serde_json::json;

    #[test]
    fn audit_assignment_named_order_has_a_separate_conflict_from_reordering() {
        let workspace = |entries: &[(&str, &str)]| {
            let mut workspace = WorkspaceDocument::new("Fixture".into());
            workspace.assignments = entries
                .iter()
                .map(|&(id, name)| Assignment {
                    id: id.into(),
                    name: name.into(),
                    role: PaneRole::Runner,
                    argv: vec!["echo".into()],
                })
                .collect();
            workspace
        };
        let base = workspace(&[("a", "A"), ("b", "B"), ("c", "C"), ("$order", "Before")]);
        let local = workspace(&[("b", "B"), ("a", "A"), ("c", "C")]);
        let incoming = workspace(&[("a", "A"), ("c", "C"), ("b", "B"), ("$order", "After")]);
        let (_, conflicts) = merge_workspace(&base, &local, &incoming, &BTreeMap::new()).unwrap();

        assert_eq!(conflicts.len(), 2);
        assert_eq!(conflicts[0].path, "/assignments/$order");
        assert_ne!(conflicts[0].path, conflicts[1].path);

        for (order, assignment) in [
            (ConflictChoice::Incoming, ConflictChoice::Local),
            (ConflictChoice::Local, ConflictChoice::Incoming),
        ] {
            let choices = BTreeMap::from([
                (conflicts[0].path.clone(), order),
                (conflicts[1].path.clone(), assignment),
            ]);
            let (result, unresolved) = merge_workspace(&base, &local, &incoming, &choices).unwrap();
            assert!(unresolved.is_empty());
            let ids: Vec<_> = result
                .assignments
                .iter()
                .map(|item| item.id.as_str())
                .collect();
            match order {
                ConflictChoice::Incoming => assert_eq!(ids, ["a", "c", "b"]),
                ConflictChoice::Local => {
                    assert_eq!(ids, ["b", "a", "c", "$order"]);
                    assert_eq!(result.assignments[3].name, "After");
                }
            }
        }
    }

    #[test]
    fn execution_context_replaces_option_conflicts_and_preserves_argv_conflicts() {
        let base = json!({"kind": "command", "command": {"argv": ["echo"], "env": ["BASE"]}});
        let local = json!({"kind": "command", "run_in_runner": true, "command": {
            "argv": ["echo", "local"], "env": []
        }});
        let incoming = json!({"kind": "command", "command": {
            "argv": ["echo", "incoming"], "env": ["CI"]
        }});
        let mut merge = Merge {
            resolutions: &BTreeMap::new(),
            conflicts: Vec::new(),
        };

        let proposed = merge.value("/actions/run", Some(&base), Some(&local), Some(&incoming));

        assert_eq!(proposed, Some(local));
        let paths: Vec<_> = merge
            .conflicts
            .iter()
            .map(|conflict| conflict.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [
                "/actions/run/command/argv",
                "/actions/run/$execution_context"
            ]
        );
    }

    #[test]
    fn new_commands_keep_argv_and_execution_context_choices_independent() {
        let base = json!({"kind": "diff"});
        let local = json!({"kind": "command", "command": {"argv": ["local"], "env": ["CI"]}});
        let incoming = json!({"kind": "command", "run_in_runner": true, "command": {
            "argv": ["incoming"], "env": []
        }});
        let argv = "/actions/run/command/argv";
        let execution = "/actions/run/$execution_context";
        let mut merge = Merge {
            resolutions: &BTreeMap::new(),
            conflicts: Vec::new(),
        };
        merge.value("/actions/run", Some(&base), Some(&local), Some(&incoming));
        let paths: Vec<_> = merge
            .conflicts
            .iter()
            .map(|conflict| conflict.path.as_str())
            .collect();
        assert_eq!(paths, [argv, execution]);

        let resolutions = BTreeMap::from([
            (argv.into(), ConflictChoice::Incoming),
            (execution.into(), ConflictChoice::Local),
        ]);
        let mut merge = Merge {
            resolutions: &resolutions,
            conflicts: Vec::new(),
        };
        let proposed = merge.value("/actions/run", Some(&base), Some(&local), Some(&incoming));
        assert!(merge.conflicts.is_empty());
        assert_eq!(
            proposed,
            Some(json!({"kind": "command", "command": {
                "argv": ["incoming"], "env": ["CI"]
            }}))
        );
    }

    #[test]
    fn action_variant_and_independent_label_changes_merge_without_conflict() {
        let base = json!({"id": "open", "label": "Open", "kind": "diff"});
        let rename = json!({"id": "open", "label": "Inspect", "kind": "diff"});
        let variant = json!({
            "id": "open", "label": "Open", "kind": "open_url", "url": "https://example.invalid"
        });
        let expected = json!({
            "id": "open", "label": "Inspect", "kind": "open_url", "url": "https://example.invalid"
        });
        for (local, incoming) in [(&rename, &variant), (&variant, &rename)] {
            let mut merge = Merge {
                resolutions: &BTreeMap::new(),
                conflicts: Vec::new(),
            };
            assert_eq!(
                merge.value("/actions/open", Some(&base), Some(local), Some(incoming)),
                Some(expected.clone())
            );
            assert!(merge.conflicts.is_empty());
        }
    }
}
