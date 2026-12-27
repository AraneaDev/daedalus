(module
  (import "dd_v1" "register_panel" (func $panel (result i32)))
  (import "dd_v1" "register_action" (func $action (result i32)))
  (import "dd_v1" "register_shortcut" (func $shortcut (result i32)))
  (global $count (mut i32) (i32.const 0))
  (func (export "on_event") (param $event i32) (result i32)
    (if (i32.eqz (local.get $event))
      (then
        (drop (call $panel))
        (drop (call $action))
        (drop (call $shortcut)))
      (else (global.set $count (i32.add (global.get $count) (i32.const 1)))))
    (global.get $count)))
