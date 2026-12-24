use super::*;

#[test]
fn snap_layout_grid_parser_resolves_real_cpp_zone_geometry_never_zero() {
    let lay = json!({
        "id": "priority_grid",
        "name": "Priority Grid",
        "type": "grid",
        "rows": 1,
        "columns": 3,
        "rowPercents": [100],
        "colPercents": [25, 50, 25],
        "cellMap": [[0, 1, 2]]
    });
    let zones = resolve_snap_layout_zones(&lay);
    assert_eq!(zones.len(), 3);
    assert!((zones[0].w_pct - 0.25).abs() < 0.01);
    assert!((zones[1].w_pct - 0.50).abs() < 0.01);
    assert!((zones[2].w_pct - 0.25).abs() < 0.01);
}

#[test]
fn window_manager_action_and_nested_layout_contract_match_cpp() {
    assert_eq!(canonical_wm_action("openLayoutEditor"), "open_layout_editor");
    assert_eq!(canonical_wm_action("showZonesPreview"), "show_zones_preview");
    let nested = json!({
        "enabled": true,
        "settings": {
            "snapZones": {
                "layouts": [
                    { "id": "col3", "name": "三列", "type": "grid", "rows": 1, "columns": 3 }
                ]
            }
        }
    });
    let arr = extract_snap_layouts_array(&nested).expect("must read /settings/snapZones/layouts");
    assert_eq!(arr.len(), 1);
}

#[test]
fn all_page_tab_icons_resolve_to_embedded_svg() {
    use crate::assets_icons::Tools3000Assets;
    use gpui_kit::AssetSource as _;
    for tab in PAGE_TABS {
        let name = tab_icon_name(tab.icon_id);
        let path = crate::assets_icons::t3k_icon_path(name);
        let loaded = Tools3000Assets.load(path.as_ref()).expect("load ok");
        assert!(loaded.is_some(), "missing svg for tab {} -> {path}", tab.id);
    }
}

#[test]
fn format_recorded_hotkey_builds_canonical_strings_and_blocks_bare_letters() {
    let mut ev = KeyDownEvent {
        keystroke: gpui_kit::Keystroke {
            modifiers: gpui_kit::Modifiers {
                control: true,
                alt: true,
                shift: false,
                platform: false,
                function: false,
            },
            key: "x".to_string(),
            key_char: None,
        },
        is_held: false,
        prefer_character_input: false,
    };
    assert_eq!(format_recorded_hotkey(&ev).as_deref(), Some("Ctrl+Alt+X"));

    // 单字母无修饰键应拒绝，防打字劫持
    ev.keystroke.modifiers.control = false;
    ev.keystroke.modifiers.alt = false;
    assert_eq!(format_recorded_hotkey(&ev), None);

    // 单独 F1 允许
    ev.keystroke.key = "f1".to_string();
    assert_eq!(format_recorded_hotkey(&ev).as_deref(), Some("F1"));

    // #249 Ctrl+Space 规范格式化（配合 intercept_keystrokes 的 stop_propagation 阻止 IME 劫持）
    ev.keystroke.modifiers.control = true;
    ev.keystroke.key = "space".to_string();
    assert_eq!(format_recorded_hotkey(&ev).as_deref(), Some("Ctrl+Space"));

    // #475 方案 B：全局模式 (!allow_single_key) 放行纯 Shift + 字母/数字/空格（随后由高危二次确认弹窗拦截确认），
    // 同时继续放行 Shift+F1 与 Ctrl+Shift+A，仅拦截无任何修饰符的裸普通输入键。
    ev.keystroke.modifiers.control = false;
    ev.keystroke.modifiers.alt = false;
    ev.keystroke.modifiers.platform = false;
    ev.keystroke.modifiers.shift = true;
    ev.keystroke.key = "a".to_string();
    assert_eq!(format_recorded_hotkey_ex(&ev, false).as_deref(), Some("Shift+A"));
    assert_eq!(format_recorded_hotkey_ex(&ev, true).as_deref(), Some("Shift+A"));
    assert_eq!(classify_global_hotkey_safety("Shift+A"), HotkeySafetyTier::DangerousCommon);
    ev.keystroke.key = "1".to_string();
    assert_eq!(format_recorded_hotkey_ex(&ev, false).as_deref(), Some("Shift+1"));
    ev.keystroke.key = "space".to_string();
    assert_eq!(format_recorded_hotkey_ex(&ev, false).as_deref(), Some("Shift+Space"));
    ev.keystroke.key = "f1".to_string();
    assert_eq!(format_recorded_hotkey_ex(&ev, false).as_deref(), Some("Shift+F1"));
    ev.keystroke.modifiers.control = true;
    ev.keystroke.key = "a".to_string();
    assert_eq!(format_recorded_hotkey_ex(&ev, false).as_deref(), Some("Ctrl+Shift+A"));
}

#[test]
fn classify_global_hotkey_safety_matches_backend_tiers() {
    for blocked in [
        "Win+L",
        "win+l",
        "Ctrl+Alt+Delete",
        "Ctrl+Alt+Del",
        "Alt+Tab",
        "Ctrl+Shift+Esc",
        "Ctrl+Shift+Escape",
        "Alt+F4",
    ] {
        assert_eq!(
            classify_global_hotkey_safety(blocked),
            HotkeySafetyTier::HardBlocked,
            "expected HardBlocked for {blocked}"
        );
    }

    for dangerous in [
        "Ctrl+A", "Ctrl+C", "Ctrl+F", "Ctrl+N", "Ctrl+P", "Ctrl+R", "Ctrl+S",
        "Ctrl+T", "Ctrl+V", "Ctrl+W", "Ctrl+X", "Ctrl+Y", "Ctrl+Z",
        "Ctrl+Tab", "Ctrl+Enter", "Ctrl+Backspace",
        "Shift+A", "Shift+1", "Shift+Space",
    ] {
        assert_eq!(
            classify_global_hotkey_safety(dangerous),
            HotkeySafetyTier::DangerousCommon,
            "expected DangerousCommon for {dangerous}"
        );
    }

    for safe in [
        "",
        "F1",
        "Shift+F1",
        "Alt+Shift+D",
        "Ctrl+Shift+F",
        "Ctrl+Alt+S",
        "Ctrl+Space",
        "Double+Ctrl",
        "Win+V",
        "Ctrl+1",
    ] {
        assert_eq!(
            classify_global_hotkey_safety(safe),
            HotkeySafetyTier::Safe,
            "expected Safe for {safe}"
        );
    }

    assert!(inline_hotkey_allows_system_combos("gst-hotkey"));
    assert!(inline_hotkey_allows_system_combos("hc-hotkey"));
    assert!(inline_hotkey_allows_system_combos("rm-to"));
    assert!(inline_hotkey_allows_system_combos("rm-pt"));
    assert!(!inline_hotkey_allows_system_combos("rm-from"));
    assert!(!inline_hotkey_allows_system_combos("wm-hk:sameAppHotkey"));
    assert!(!inline_hotkey_allows_system_combos("workflow:preset.clean_copy"));
    assert!(!inline_hotkey_allows_system_combos("setting:cap-sc-pin"));
    assert!(inline_hotkey_blocks_hard_reserved("wm-hk:sameAppHotkey"));
    assert!(inline_hotkey_blocks_hard_reserved("workflow:preset.clean_copy"));
    assert!(inline_hotkey_blocks_hard_reserved("setting:rem-shortcut"));
    assert!(!inline_hotkey_blocks_hard_reserved("gst-hotkey"));
}

#[test]
fn async_wake_flag_notifies_immediately_and_exits_cleanly_when_dropped() {
    let (flag, rx) = AsyncWakeFlag::new();
    let raw_dirty = flag.dirty_flag();
    assert!(!raw_dirty.load(Ordering::Acquire));

    flag.store(true, Ordering::Release);
    assert!(raw_dirty.load(Ordering::Acquire));
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_ok());

    // 释放全部 Sender 后接收端自动感知 Disconnected，确保关窗零线程泄漏
    drop(flag);
    assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
}

#[test]
fn parse_stats_history_value_normalizes_and_sorts_object_map() {
    let raw = json!({
        "2026-12-10": {
            "totalKeys": 420,
            "leftClicks": 80,
            "rightClicks": 12,
            "mouseDistance": 9600.0,
            "scrolls": 35,
            "keyMap": { "65": 50, "32": 90 }
        },
        "2026-12-08": {
            "totalKeys": 150,
            "leftClicks": 20,
            "rightClicks": 5,
            "mouseDistance": 3200.0,
            "scrolls": 10,
            "keyMap": { "13": 18 }
        }
    });
    let rows = parse_stats_history_value(&raw);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get("date").and_then(Value::as_str), Some("2026-12-08"));
    assert_eq!(rows[0].get("totalKeys").and_then(Value::as_u64), Some(150));
    assert_eq!(rows[1].get("date").and_then(Value::as_str), Some("2026-12-10"));
    assert_eq!(rows[1].get("leftClicks").and_then(Value::as_u64), Some(80));
    assert_eq!(rows[1].pointer("/keyMap/32").and_then(Value::as_u64), Some(90));
}

#[test]
fn process_icon_prefetch_normalizes_dedupes_neg_caches_and_chunks_at_64() {
    assert_eq!(
        normalize_process_icon_lookup_name("  \"C:\\Program Files\\VSCode\\Code.EXE\" "),
        Some("code.exe".to_string())
    );
    assert_eq!(normalize_process_icon_lookup_name(""), None);
    assert_eq!(normalize_process_icon_lookup_name("^(chrome|msedge)\\.exe$"), None);
    assert_eq!(normalize_process_icon_lookup_name("*game*.exe"), None);

    let mut queried = HashSet::new();
    queried.insert("already_queried.exe".to_string());
    let mut inflight = HashSet::new();
    inflight.insert("in_flight.exe".to_string());

    let mut inputs = vec![
        "Code.exe".to_string(),
        "code.exe".to_string(),
        "already_queried.exe".to_string(),
        "in_flight.exe".to_string(),
        "cached.exe".to_string(),
        "*wildcard*".to_string(),
    ];
    for i in 0..70 {
        inputs.push(format!("app_{i}.exe"));
    }

    let batches = plan_process_icon_batches(inputs, &queried, &inflight, |n| n == "cached.exe");
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].len(), 64);
    assert_eq!(batches[1].len(), 7); // 1 (code.exe) + 70 (app_0..69) = 71 -> 64 + 7
    assert_eq!(batches[0][0], "code.exe");
}

#[test]
fn feedback_screenshot_counter_handles_multi_and_legacy_keys() {
    let mut map = HashMap::new();
    assert_eq!(count_feedback_screenshots_from_strings(&map), 0);

    map.insert("fb_screenshot_uri".into(), "data:image/png;base64,AA==".into());
    assert_eq!(count_feedback_screenshots_from_strings(&map), 1);

    map.insert(
        "fb_screenshots_json".into(),
        json!([
            {"name": "1.png", "size": 10, "dataUri": "data:image/png;base64,AA=="},
            {"name": "2.png", "size": 10, "dataUri": "data:image/png;base64,BB=="},
            {"name": "empty.png", "size": 0, "dataUri": ""}
        ])
        .to_string(),
    );
    assert_eq!(count_feedback_screenshots_from_strings(&map), 2);
}
