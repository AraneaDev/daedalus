use super::{ActionEvent, Shape, VERSION, definitions};
use serde_json::{Value, json};

/// Discovery document shared by offline export and the JSON-RPC stdio bridge.
pub fn openrpc() -> Value {
    let mut methods = vec![
        json!({
            "name": "rpc.discover",
            "summary": "Return this OpenRPC document.",
            "paramStructure": "by-name", "params": [],
            "result": {"name": "document", "schema": {
                "type": "object", "required": ["openrpc", "info", "methods"]
            }}
        }),
        json!({
            "name": "daemon.subscribe",
            "summary": "Start receiving daemon.event notifications from the current tail.",
            "paramStructure": "by-name", "params": [],
            "result": {"name": "success", "schema": {"const": true}}
        }),
        json!({
            "name": "daemon.unsubscribe",
            "summary": "Stop receiving daemon.event notifications.",
            "paramStructure": "by-name", "params": [],
            "result": {"name": "success", "schema": {"const": true}}
        }),
        json!({
            "name": "daemon.event",
            "summary": "Server notification for a subscribed action event.",
            "paramStructure": "by-name",
            "params": [{"name": "event", "required": true, "schema": ActionEvent::reply_shape()}]
        }),
    ];
    methods.extend(definitions().iter().map(|action| {
        json!({
            "name": action.id,
            "summary": action.description,
            "x-mutates": action.mutates,
            "paramStructure": "by-name",
            "params": [{"name": "call", "required": true, "schema": action.input_schema}],
            "result": {"name": "reply", "schema": action.output_schema}
        })
    }));
    let mut document = json!({
        "openrpc": "1.3.2",
        "info": {"title": "Daedalus stdio", "version": VERSION.to_string()}
    });
    document["methods"] = Value::Array(methods);
    document
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::ActionOrigin;
    use crate::actions_v2::{EventCursor, action_ids, catalog, schema};
    use std::collections::BTreeMap;
    use uuid::Uuid;

    #[test]
    fn openrpc_matches_every_catalog_entry_and_only_the_bridge_extras() {
        let doc = openrpc();
        assert_eq!(doc["openrpc"], "1.3.2");
        assert_eq!(doc["info"]["version"], VERSION.to_string());
        assert!(!doc["info"]["title"].as_str().unwrap().is_empty());
        let mut methods = BTreeMap::new();
        for method in doc["methods"].as_array().unwrap() {
            let name = method["name"].as_str().unwrap();
            assert!(methods.insert(name, method).is_none(), "duplicate {name}");
            assert_eq!(method["paramStructure"], "by-name", "{name}");
            if name != "daemon.event" {
                assert!(method["result"]["name"].is_string(), "{name}");
                assert!(method["result"]["schema"].is_object(), "{name}");
            }
        }
        let actions = catalog();
        assert_eq!(actions.len(), action_ids().len());
        for (id, action) in action_ids().iter().copied().zip(actions) {
            assert_eq!(action.id, id);
            let method = methods.remove(id).unwrap();
            assert_eq!(method["summary"], action.description);
            assert_eq!(method["x-mutates"], action.mutates);
            assert_eq!(method["params"].as_array().unwrap().len(), 1);
            let param = &method["params"][0];
            assert_eq!(param["name"], "call");
            assert_eq!(param["required"], true);
            assert_eq!(param["schema"], action.input_schema, "{id}");
            assert_eq!(
                param["schema"]["properties"]["request"]["properties"]["action"]["const"],
                id
            );
            assert_eq!(method["result"]["schema"], action.output_schema, "{id}");
        }
        for name in ["daemon.subscribe", "daemon.unsubscribe", "rpc.discover"] {
            let method = methods.remove(name).unwrap();
            assert_eq!(method["params"], json!([]));
            if name == "rpc.discover" {
                assert!(schema::accepts(&method["result"]["schema"], &doc));
            } else {
                assert_eq!(method["result"]["schema"]["const"], true);
            }
        }
        let notification = methods.remove("daemon.event").unwrap();
        assert!(methods.is_empty());
        assert!(notification.get("result").is_none());
        assert_eq!(notification["params"].as_array().unwrap().len(), 1);
        let param = &notification["params"][0];
        assert_eq!(param["name"], "event");
        assert_eq!(param["required"], true);
        let event = ActionEvent {
            cursor: EventCursor {
                epoch: Uuid::new_v4(),
                sequence: 42,
            },
            action: "workspace.list".into(),
            workspace_id: None,
            origin: ActionOrigin::DaemonRpc,
        };
        let mut value = serde_json::to_value(event).unwrap();
        assert!(schema::accepts_reply(&param["schema"], &value));
        value.as_object_mut().unwrap().remove("cursor");
        assert!(!schema::accepts_reply(&param["schema"], &value));
    }
}

#[test]
fn discovery_excludes_nil_mutation_ids() {
    let doc = openrpc();
    for method in doc["methods"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["x-mutates"] == true)
    {
        let id = &method["params"][0]["schema"]["properties"]["request_id"];
        assert!(!super::schema::accepts(id, &json!(uuid::Uuid::nil())));
        assert!(super::schema::accepts(id, &json!(uuid::Uuid::new_v4())));
    }
}
