use super::*;

const MANIFEST: &[u8] = include_bytes!("../../../../examples/plugins/counter.json");

fn module(body: &str) -> Vec<u8> {
    wat::parse_str(format!(
        "(module (func (export \"on_event\") (param i32) (result i32) {body}))"
    ))
    .unwrap()
}

#[test]
fn plugins_reject_unknown_api_and_ambient_access() {
    let mut host = Host::default();
    let v2 = String::from_utf8_lossy(MANIFEST).replace("\"api\": 1", "\"api\": 2");
    assert_eq!(
        host.load(v2.as_bytes(), &module("i32.const 0")),
        Err(PluginError::Version)
    );
    for import in [
        r#"(import "wasi_snapshot_preview1" "fd_write" (func))"#,
        r#"(import "dd_v1" "read" (func))"#,
        r#"(import "dd_v1" "register_panel" (func (param i32)))"#,
        "(func $start unreachable) (start $start)",
    ] {
        let wasm = wat::parse_str(format!("(module {import})")).unwrap();
        assert_eq!(host.load(MANIFEST, &wasm), Err(PluginError::Denied));
    }
}

#[test]
fn plugins_bound_faults_per_instance() {
    let mut host = Host::default();
    let counter = wat::parse_str(include_str!("../../../../examples/plugins/counter.wat")).unwrap();
    let healthy = host.load(MANIFEST, &counter).unwrap();
    host.set_grant(&healthy, Grant::Action, true).unwrap();
    assert_eq!(host.invoke(&healthy, 0), Ok(0));
    assert_eq!(host.invoke(&healthy, 1), Ok(1));
    let manifest = String::from_utf8_lossy(MANIFEST).replace("counter", "fault");
    for (body, error) in [
        ("(loop br 0) unreachable", PluginError::Limit),
        ("unreachable", PluginError::Trap),
    ] {
        let bad = host.load(manifest.as_bytes(), &module(body)).unwrap();
        assert_eq!(host.invoke(&bad, 0), Err(error));
        assert_eq!(host.status(&bad).unwrap().error, Some(error));
    }
    assert_eq!(host.invoke(&healthy, 1), Ok(2));
}

#[test]
fn plugins_bound_input_memory_and_instances() {
    let mut host = Host::default();
    let wasm = module("i32.const 0");
    assert_eq!(
        host.load(MANIFEST, &vec![0; MAX_MODULE_BYTES + 1]),
        Err(PluginError::Limit)
    );
    assert_eq!(
        host.load(&[0; MAX_MANIFEST_BYTES + 1], &wasm),
        Err(PluginError::Limit)
    );
    for initial in [16, 17] {
        let grow = wat::parse_str(format!(
            r#"(module (memory {initial})
            (func (export "on_event") (param i32) (result i32)
                i32.const 1 memory.grow))"#
        ))
        .unwrap();
        let result = host.load(MANIFEST, &grow);
        if initial == 16 {
            let key = result.unwrap();
            assert_eq!(host.invoke(&key, 0), Err(PluginError::Limit));
            assert!(host.remove(&key));
        } else {
            assert_eq!(result, Err(PluginError::Limit));
        }
    }
    for i in 0..MAX_PLUGINS {
        let manifest = String::from_utf8_lossy(MANIFEST).replace("counter", &format!("c{i}"));
        host.load(manifest.as_bytes(), &wasm).unwrap();
    }
    assert_eq!(host.load(MANIFEST, &wasm), Err(PluginError::Limit));
}

#[test]
fn plugins_pending_includes_registration_after_a_full_queue() {
    let mut host = Host::default();
    let registration = wat::parse_str(
        r#"(module
            (import "dd_v1" "register_action" (func $action (result i32)))
            (import "dd_v1" "register_shortcut" (func $shortcut (result i32)))
            (func (export "on_event") (param $event i32) (result i32)
                (if (result i32) (i32.eqz (local.get $event))
                    (then
                        (drop (call $action))
                        (i32.mul (i32.const 42) (call $shortcut)))
                    (else (i32.const 1)))))"#,
    )
    .unwrap();
    let key = host.load(MANIFEST, &registration).unwrap();
    assert!(!host.has_pending());
    host.set_grant(&key, Grant::Action, true).unwrap();
    let old = host.set_grant(&key, Grant::Shortcut, true).unwrap();
    assert_eq!(host.invoke(&key, 0), Ok(0));
    for _ in 0..16 {
        host.dispatch(&key, old).unwrap();
    }
    let current = host.set_grant(&key, Grant::Shortcut, false).unwrap();
    assert!(host.has_pending());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while host.has_pending() {
        assert!(std::time::Instant::now() < deadline);
        host.poll();
        std::thread::yield_now();
    }
    assert_eq!(host.status(&key).unwrap().value, 42);
    assert!(!host.status(&key).unwrap().registered(Grant::Shortcut));
    assert_eq!(host.dispatch(&key, old), Err(PluginError::Denied));
    host.dispatch(&key, current).unwrap();
    assert!(host.has_pending());
}

#[test]
fn plugins_revoke_at_capacity_and_reload() {
    let mut host = Host::default();
    let counter = wat::parse_str(include_str!("../../../../examples/plugins/counter.wat")).unwrap();
    let key = host.load(MANIFEST, &counter).unwrap();
    assert_eq!(host.invoke(&key, 1), Err(PluginError::Denied));
    host.set_grant(&key, Grant::Shortcut, true).unwrap();
    host.invoke(&key, 0).unwrap();
    assert!(!host.status(&key).unwrap().registered(Grant::Shortcut));
    let old = host.set_grant(&key, Grant::Action, true).unwrap();
    host.invoke(&key, 0).unwrap();
    assert!(host.status(&key).unwrap().registered(Grant::Shortcut));
    for _ in 0..16 {
        host.dispatch(&key, old).unwrap();
    }
    assert_eq!(host.dispatch(&key, old), Err(PluginError::Limit));
    host.set_grant(&key, Grant::Action, false).unwrap();
    assert!(!host.status(&key).unwrap().registered(Grant::Shortcut));
    assert_eq!(host.dispatch(&key, old), Err(PluginError::Denied));
    host.poll();
    assert!(host.remove(&key));
    assert_eq!(host.load(MANIFEST, &counter), Ok(key.clone()));
    assert!(!host.status(&key).unwrap().granted(Grant::Action));
    host.set_grant(&key, Grant::Action, true).unwrap();
    assert_eq!(host.invoke(&key, 0), Ok(0));
    assert_eq!(host.dispatch(&key, old), Err(PluginError::Denied));
}

#[test]
fn plugins_bind_identity_to_both_inputs_and_require_plain_labels() {
    let mut host = Host::default();
    let wasm = module("i32.const 1");
    let original = host.load(MANIFEST, &wasm).unwrap();
    let changed = host.load(MANIFEST, &module("i32.const 2")).unwrap();
    assert_ne!(original, changed);
    let mut bytes = MANIFEST.to_vec();
    bytes.push(b' ');
    assert_ne!(host.load(&bytes, &wasm).unwrap(), original);
    for (field, invalid) in [
        ("counter", "../local"),
        ("Teller", "bad\\nlabel"),
        ("Verhoog", "bad\\u001b[0m"),
    ] {
        let bytes = String::from_utf8_lossy(MANIFEST).replace(field, invalid);
        assert_eq!(
            host.load(bytes.as_bytes(), &wasm),
            Err(PluginError::Invalid)
        );
    }
}

#[test]
fn plugins_do_not_execute_guest_until_invoked() {
    let mut host = Host::default();
    let wasm = wat::parse_str(
        r#"(module
        (import "dd_v1" "register_panel" (func $panel (result i32)))
        (func (export "on_event") (param i32) (result i32) call $panel))"#,
    )
    .unwrap();
    let key = host.load(MANIFEST, &wasm).unwrap();
    assert_eq!(host.invoke(&key, 0), Ok(1));
    host.set_grant(&key, Grant::Panel, true).unwrap();
    assert_eq!(host.invoke(&key, 0), Ok(0));
    assert!(host.status(&key).unwrap().registered(Grant::Panel));
    host.set_grant(&key, Grant::Panel, false).unwrap();
    assert!(!host.status(&key).unwrap().registered(Grant::Panel));
    assert_eq!(host.invoke(&key, 0), Ok(1));
}

#[test]
fn plugins_ignore_old_results_on_revoke() {
    let wasm = wat::parse_str(
        r#"(module
        (import "dd_v1" "register_action" (func $action (result i32)))
        (func (export "on_event") (param i32) (result i32)
            call $action drop local.get 0))"#,
    )
    .unwrap();
    let mut host = Host::default();
    let key = host.load(MANIFEST, &wasm).unwrap();
    let generation = host.set_grant(&key, Grant::Action, true).unwrap();
    assert_eq!(host.invoke(&key, 1), Ok(1));
    assert_eq!(host.invoke(&key, 0), Ok(0));
    host.dispatch(&key, generation).unwrap();
    host.set_grant(&key, Grant::Action, false).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !host.poll() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    let status = host.status(&key).unwrap();
    assert_eq!(status.value, 0);
    assert!(!status.registered(Grant::Action));
    assert_eq!(status.error, None);
}
