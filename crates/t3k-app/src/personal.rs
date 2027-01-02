use crate::{composition::HostCompositionRoot, runtime_wiring::P1RuntimeCoordinator};
use serde_json::{Value, json};
use t3k_config::ConfigStore;
use t3k_extension_sdk::RpcError;
pub(crate) const HOTKEY: &str = "Open Developer Toolbox";
pub(crate) const VAULT_HOTKEY: &str = "Open Password Vault";
pub(crate) const VAULT_HOTKEY_DEFAULT: &str = "Ctrl+Alt+P";
const TOOLS: &[&str] = &[
    "Json",
    "Table",
    "Diff",
    "Curl",
    "Cron",
    "Regex",
    "BackendConvert",
    "Calculator",
    "Statistics",
    "Delimiter",
    "Sets",
    "Text",
    "Time",
    "Image",
    "Qr",
    "Token",
    "Password",
    "Hosts",
    "Env",
];
pub(crate) fn enabled(cfg: &ConfigStore) -> bool {
    cfg.get_value("/plugins/dev_toolbox/enabled")
        .or_else(|| cfg.get_value("/dev_toolbox/enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}
fn settings(cfg: &ConfigStore) -> Value {
    let mut v = cfg
        .get_value("/dev_toolbox")
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    for tool in TOOLS {
        v.as_object_mut()
            .unwrap()
            .entry(format!("tool{tool}Enabled"))
            .or_insert(json!(true));
    }
    for kind in ["json", "codec"] {
        for (name, val) in [
            ("HistoryEnabled", json!(true)),
            ("MaxDays", json!(90)),
            ("MaxItems", json!(500)),
            ("MaxMiB", json!(100)),
        ] {
            v.as_object_mut()
                .unwrap()
                .entry(format!("{kind}{name}"))
                .or_insert(val);
        }
    }
    v["enabled"] = json!(enabled(cfg));
    v
}
fn patch(cfg: &ConfigStore, values: &Value) -> Result<Value, RpcError> {
    let bad = || RpcError::new("INVALID_PARAMS", "invalid developer toolbox setting");
    let mut current = settings(cfg);
    for (key, v) in values.as_object().ok_or_else(bad)? {
        let valid = match key.as_str() {
            "enabled" | "jsonHistoryEnabled" | "codecHistoryEnabled" => v.is_boolean(),
            "jsonMaxDays" | "codecMaxDays" => v.as_u64().is_some_and(|n| (1..=3650).contains(&n)),
            "jsonMaxItems" | "codecMaxItems" => v.as_u64().is_some_and(|n| (1..=5000).contains(&n)),
            "jsonMaxMiB" | "codecMaxMiB" => v.as_u64().is_some_and(|n| (1..=2048).contains(&n)),
            _ => v.is_boolean() && TOOLS.iter().any(|t| key == &format!("tool{t}Enabled")),
        };
        if !valid {
            return Err(bad());
        }
        current[key] = v.clone();
    }
    cfg.merge_patch(
        &json!({"dev_toolbox":current,"plugins":{"dev_toolbox":{"enabled":current["enabled"]}}}),
        t3k_config::constants::WILDCARD_NOTIFICATION_KEY,
    )
    .map_err(|_| RpcError::new("SAVE_ERROR", "cannot save developer toolbox settings"))?;
    Ok(current)
}
pub(crate) fn open(coord: &P1RuntimeCoordinator) -> bool {
    if !enabled(coord.config_store()) {
        return false;
    }
    coord.flush_persisted_config_now();
    let style = crate::clipboard_ui_bridge::build_clipboard_appearance_payload(coord);
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let args = vec![
        "--standalone=dev_toolbox".into(),
        format!("--dev-root={}", coord.data_dir().display()),
        format!("--dev-owner={}", std::process::id()),
        format!(
            "--lang={}",
            style["languageTag"].as_str().unwrap_or("zh-CN")
        ),
        format!(
            "--accent={}",
            style["accentColor"].as_str().unwrap_or("blue")
        ),
        if style["dark"] == true {
            "--dark".into()
        } else {
            "--light".into()
        },
    ];
    crate::elevation::launch_medium_program(exe.with_file_name("Tools3000_GpuiHost.exe"), args)
        .is_ok()
}
pub(crate) fn register(root: &HostCompositionRoot) -> Result<(), String> {
    for name in [
        "clipboard.getLanSync",
        "clipboard.setLanSync",
        "clipboard.createLanPair",
        "clipboard.removeLanDevice",
        "clipboard.lanOpenReceivedDir",
        "clipboard.lanSendFile",
        "clipboard.lanSendPath",
        "clipboard.lanSendText",
        "clipboard.lanSendItem",
    ] {
        root.register_host_fn(name, move |req| {
            Ok(crate::lan::dispatch(name, &req.payload).unwrap_or_else(|| json!({"ok":false})))
        })?;
    }
    for (name, write) in [
        ("clipboard.getDriveSync", false),
        ("clipboard.setDriveSync", true),
    ] {
        let data = root.supervisor().data_dir().to_owned();
        root.register_host_fn(name, move |req| {
            Ok(crate::drive::settings(&data, write.then_some(&req.payload)))
        })?;
    }
    let cfg = root.config();
    root.register_host_fn("devToolbox.getSettings", move |_| Ok(settings(&cfg)))?;
    let coord = root.coordinator();
    root.register_host_fn("devToolbox.open", move |_| {
        Ok(json!({"success":open(&coord)}))
    })?;
    let coord = root.coordinator();
    let sync = root.domain_sync();
    root.register_host_fn("devToolbox.updateSettings", move |req| {
        let updated = patch(
            coord.config_store(),
            req.payload.get("settings").unwrap_or(&req.payload),
        )?;
        coord.flush_persisted_config_now();
        sync.on_config_key_changed("/dev_toolbox");
        Ok(json!({"success":true,"settings":updated}))
    })?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compatibility() {
        let cfg = ConfigStore::from_value(
            json!({"plugins":{"dev_toolbox":{"enabled":true}},"dev_toolbox":{"toolJsonEnabled":false,"codecMaxItems":33},"unknown":{"flag":true}}),
        );
        let v = settings(&cfg);
        assert!(enabled(&cfg));
        assert_eq!(v["toolJsonEnabled"], false);
        assert_eq!(v["codecMaxItems"], 33);
        assert!(patch(&cfg, &json!({"codecMaxItems":0,"enabled":false})).is_err());
        assert!(enabled(&cfg));
        patch(&cfg, &json!({"enabled":false})).unwrap();
        assert!(!enabled(&cfg));
        assert_eq!(cfg.snapshot()["unknown"]["flag"], true);
    }
}

pub(crate) static HOST: std::sync::OnceLock<std::sync::Weak<P1RuntimeCoordinator>> =
    std::sync::OnceLock::new();
pub(crate) extern "C" fn filter(p: *const std::ffi::c_char, len: usize) -> i32 {
    if p.is_null() {
        return 1;
    }
    // ClipboardStore supplies a borrowed UTF-8 slice valid for the duration of this call.
    let data = unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) };
    std::str::from_utf8(data).map_or(1, |s| crate::vault::protected_text(s) as i32)
}
pub(crate) fn refresh_filter() {
    if let Some(coord) = HOST.get().and_then(std::sync::Weak::upgrade) {
        coord
            .clipboard_mgr()
            .with_store(|s| s.set_password_filter(Some(filter)));
        let mgr = coord.clipboard_mgr();
        for item in mgr.paste_queue_snapshot().items {
            if mgr.is_protected(&item.inline_text)
                || (item.history_id != 0 && mgr.get_item_json(item.history_id).is_none())
            {
                mgr.paste_queue()
                    .remove_by_queue_item_id(item.queue_item_id);
            }
        }
        crate::clipboard_ui_bridge::sync_paste_queue_state_everywhere(&coord);
        crate::clipboard_ui_bridge::refresh_current_clipboard_view(&coord, 0);
    }
}
pub(crate) fn start(coord: &std::sync::Arc<P1RuntimeCoordinator>) {
    let mgr = coord.clipboard_mgr();
    let _ = HOST.set(std::sync::Arc::downgrade(coord));
    t3k_hooks::keyboard_hook::install_private_input_guard(crate::vault::private_input_active);
    crate::lan::start(coord.data_dir(), mgr.clone(), crate::vault::protected_text);
    crate::drive::start(coord);
}

pub(crate) fn clip_action(coord: &std::sync::Arc<P1RuntimeCoordinator>, method: &str, p: &Value) {
    let id = p["id"].as_u64().unwrap_or(0);
    let mgr = coord.clipboard_mgr();
    match method {
        "openVault" => {
            crate::clipboard_ui_bridge::hide_clipboard_window_and_mark(coord, "vault");
            crate::vault::open();
        }
        "protectText" => {
            let Some(item) = mgr.get_item_json(id) else {
                return;
            };
            if item["kind"] != "text"
                || item["updatedAt"].as_u64() != p["updatedAt"].as_u64()
                || item["deletedAtMs"].as_u64().unwrap_or(0) > 0
            {
                return;
            }
            let Some(value) = item["text"].as_str() else {
                return;
            };
            if value.trim().is_empty() || mgr.is_protected(value) {
                return;
            }
            let expected = zeroize::Zeroizing::new(value.to_owned());
            let host = coord.clone();
            crate::clipboard_ui_bridge::hide_clipboard_window_and_mark(coord, "vault");
            let before = mgr.clone();
            let stamp = item["updatedAt"].as_u64();
            let available = move |raw: &str| {
                let queue = before.paste_queue_snapshot();
                !queue.auto_filling
                    && !queue.items.iter().any(|i| i.history_id == id)
                    && before.get_settings().enabled
                    && before.get_item_json(id).is_some_and(|record| {
                        record["kind"] == "text"
                            && record["updatedAt"].as_u64() == stamp
                            && record["text"] == raw
                            && record["deletedAtMs"].as_u64().unwrap_or(0) == 0
                    })
            };
            if !available(value) {
                host.show_toast_best_effort("记录已改变或正在粘贴队列中");
                return;
            }
            crate::vault::transfer_checked(value.to_owned(), available, move || {
                let result = host
                    .clipboard_mgr()
                    .with_store(|s| s.remove_protected_source(id, &expected));
                if result != 1 {
                    host.show_toast_best_effort("密码已保存，请检查原记录是否已完全移除");
                }
                refresh_filter();
            });
        }
        "sendPhone" => {
            let coord = coord.clone();
            let _ = std::thread::Builder::new()
                .name("send-to-phone".into())
                .spawn(move || {
                    let r = crate::lan::dispatch("clipboard.lanSendItem", &json!({"id":id}))
                        .unwrap_or_default();
                    coord.show_toast_best_effort(if r["ok"] == true {
                        "已发送或加入待发队列"
                    } else {
                        "发送失败，请检查手机连接与同步设置"
                    });
                });
        }
        "diffItems" => {
            let Some(ids) = p["ids"].as_array().filter(|a| a.len() == 2 && a[0] != a[1]) else {
                return;
            };
            let cfg = coord.config_store();
            if !enabled(cfg) || cfg.get_value("/dev_toolbox/toolDiffEnabled") == Some(json!(false))
            {
                coord.show_toast_best_effort("请先启用开发工具箱与文本对比");
                return;
            }
            let mut payload = json!({"createdAtMs":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64});
            for (name, id) in ["left", "right"].into_iter().zip(ids) {
                let Some(item) = mgr.get_item_json(id.as_u64().unwrap_or(0)) else {
                    return;
                };
                if !matches!(item["kind"].as_str(), Some("text" | "color")) {
                    return;
                }
                let Some(text) = item["text"].as_str() else {
                    return;
                };
                if mgr.is_protected(text) || text.len() > 10 << 20 {
                    return;
                }
                payload[name] = json!(text);
                payload[format!("{name}Label")] =
                    json!(format!("#{id} {}", item["note"].as_str().unwrap_or("")));
            }
            let path = coord.data_dir().join("dev_toolbox_pending_diff.json");
            if t3k_system::fs_atomic::atomic_write_str(&path, &payload.to_string()).is_ok() {
                crate::clipboard_ui_bridge::hide_clipboard_window_and_mark(coord, "diff");
                if !open(coord) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        "openInToolbox" => {
            let cfg = coord.config_store();
            if !enabled(cfg) {
                coord.show_toast_best_effort("请先启用开发工具箱");
                return;
            }
            let Some(item) = mgr.get_item_json(id) else {
                return;
            };
            if !matches!(item["kind"].as_str(), Some("text" | "color"))
                || item["deletedAtMs"].as_u64().unwrap_or(0) > 0
            {
                return;
            }
            let Some(text) = item["text"].as_str() else {
                return;
            };
            if text.trim().is_empty() || mgr.is_protected(text) || text.len() > (10 << 20) {
                return;
            }
            let tool = p["tool"].as_str().unwrap_or("auto");
            let payload = json!({
                "tool": tool,
                "text": text,
                "label": format!("#{id} {}", item["note"].as_str().unwrap_or("")),
                "createdAtMs": std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
            });
            let path = coord.data_dir().join("dev_toolbox_pending_open.json");
            if t3k_system::fs_atomic::atomic_write_str(&path, &payload.to_string()).is_ok() {
                crate::clipboard_ui_bridge::hide_clipboard_window_and_mark(coord, "dev_toolbox");
                if !open(coord) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod personal_tests {
    use super::*;
    use t3k_config::PersistedConfigManager;

    #[test]
    fn legacy_config_roundtrip() {
        let dir = std::env::temp_dir().join(format!("t3k_cfg_personal_{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let old = json!({
            "plugins":{"dev_toolbox":{"enabled":true,"custom":"keep"}},
            "dev_toolbox":{"toolJsonEnabled":false,"jsonMaxDays":72,"futureOption":12},
            "clipboard":{"clearQueryOnShow":false,"maxItems":4321},
            "legacyExtension":{"custom":["保留",11]}
        });
        std::fs::write(dir.join("config.json"), old.to_string()).unwrap();
        {
            let (mgr, _) = PersistedConfigManager::open(&dir).unwrap();
            let mgr = std::sync::Arc::new(mgr);
            let cfg = std::sync::Arc::new(ConfigStore::new());
            cfg.replace_root(mgr.store().snapshot(), "*").unwrap();
            crate::runtime_wiring::connect_persistence(&cfg, &mgr);
            assert!(enabled(&cfg));
            assert_eq!(settings(&cfg)["toolJsonEnabled"], false);
            assert!(patch(&cfg, &json!({"jsonMaxDays":0})).is_err());
            patch(
                &cfg,
                &json!({"enabled":false,"toolJsonEnabled":true}),
            )
            .unwrap();
            mgr.flush().unwrap();
        }
        {
            let (mgr, _) = PersistedConfigManager::open(&dir).unwrap();
            let after = mgr.store().snapshot();
            assert!(!enabled(mgr.store()));
            assert_eq!(after["plugins"]["dev_toolbox"]["custom"], "keep");
            assert_eq!(after["dev_toolbox"]["toolJsonEnabled"], true);
            assert_eq!(after["dev_toolbox"]["jsonMaxDays"], 72);
            assert_eq!(after["dev_toolbox"]["futureOption"], 12);
            assert_eq!(after["legacyExtension"], old["legacyExtension"]);
            assert_eq!(after["clipboard"]["clearQueryOnShow"], false);
            assert_eq!(after["clipboard"]["maxItems"], 4321);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
