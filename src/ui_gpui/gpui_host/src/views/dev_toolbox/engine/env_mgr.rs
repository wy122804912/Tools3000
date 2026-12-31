//! HKCU environment variable profile switcher, read-only HKLM viewer,
//! PATH health inspector (valid / missing / duplicate), and WM_SETTINGCHANGE broadcaster.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
        },
        UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE},
    },
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvProfile {
    pub id: String,
    pub name: String,
    /// Multi-line `KEY=VALUE` pairs applied to HKCU\Environment.
    pub vars: String,
}

impl Default for EnvProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            vars: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvProfilesStore {
    pub profiles: Vec<EnvProfile>,
    pub active_id: String,
}

impl Default for EnvProfilesStore {
    fn default() -> Self {
        Self {
            profiles: vec![
                EnvProfile {
                    id: "jdk17".into(),
                    name: "JDK 17".into(),
                    vars: "JAVA_HOME=C:\\Program Files\\Java\\jdk-17".into(),
                },
                EnvProfile {
                    id: "proxy-on".into(),
                    name: "Proxy ON".into(),
                    vars: "HTTP_PROXY=http://127.0.0.1:7890\nHTTPS_PROXY=http://127.0.0.1:7890".into(),
                },
                EnvProfile {
                    id: "proxy-off".into(),
                    name: "Proxy OFF".into(),
                    vars: "HTTP_PROXY=\nHTTPS_PROXY=".into(),
                },
            ],
            active_id: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStatus {
    Valid,
    Missing,
    Duplicate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathEntryInfo {
    pub raw: String,
    pub is_user: bool,
    pub status: PathStatus,
}

pub fn store_path(root: &Path) -> PathBuf {
    root.join("dev_toolbox").join("env_profiles.json")
}

pub fn load_store(root: &Path) -> EnvProfilesStore {
    fs::read(store_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice::<EnvProfilesStore>(&b).ok())
        .unwrap_or_default()
}

pub fn save_store(root: &Path, store: &EnvProfilesStore) -> Result<(), String> {
    let path = store_path(root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
    fs::write(path, data).map_err(|e| e.to_string())
}

pub fn parse_kv_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                return None;
            }
            let (k, v) = t.split_once('=')?;
            let key = k.trim();
            if key.is_empty() {
                None
            } else {
                Some((key.to_string(), v.trim().to_string()))
            }
        })
        .collect()
}

pub fn inspect_path_entries(
    user_path: &str,
    system_path: &str,
    exists_fn: impl Fn(&str) -> bool,
) -> Vec<PathEntryInfo> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let mut push = |raw: &str, is_user: bool| {
        let t = raw.trim();
        if t.is_empty() {
            return;
        }
        let norm = t.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        let is_dup = !seen.insert(norm);
        let status = if is_dup {
            PathStatus::Duplicate
        } else if exists_fn(t) {
            PathStatus::Valid
        } else {
            PathStatus::Missing
        };
        out.push(PathEntryInfo {
            raw: t.to_string(),
            is_user,
            status,
        });
    };
    for p in system_path.split(';') {
        push(p, false);
    }
    for p in user_path.split(';') {
        push(p, true);
    }
    out
}

pub fn clean_user_path(
    user_path: &str,
    system_path: &str,
    exists_fn: impl Fn(&str) -> bool,
) -> (String, usize) {
    let mut seen: HashSet<String> = system_path
        .split(';')
        .map(|s| s.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut kept = Vec::new();
    let mut removed = 0usize;
    for raw in user_path.split(';') {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let norm = t.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        if !exists_fn(t) || !seen.insert(norm) {
            removed += 1;
            continue;
        }
        kept.push(t);
    }
    (kept.join(";"), removed)
}

fn expand_percent_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let name: String = chars[i + 1..i + 1 + end].iter().collect();
                if let Ok(val) = std::env::var(&name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(&name);
                    out.push('%');
                }
                i += end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn read_reg_string(root: HKEY, subkey: PCWSTR, name: PCWSTR) -> String {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, subkey, None, KEY_READ, &mut hkey).is_err() {
            return String::new();
        }
        let mut buf_bytes = 0u32;
        let mut kind = REG_VALUE_TYPE::default();
        let _ = RegQueryValueExW(hkey, name, None, Some(&mut kind), None, Some(&mut buf_bytes));
        if buf_bytes == 0 || buf_bytes > 256 * 1024 {
            let _ = RegCloseKey(hkey);
            return String::new();
        }
        let mut buf = vec![0u16; (buf_bytes as usize).div_ceil(2)];
        let res = RegQueryValueExW(
            hkey,
            name,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut buf_bytes),
        );
        let _ = RegCloseKey(hkey);
        if res.is_err() {
            return String::new();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
}

pub fn read_user_path() -> String {
    read_reg_string(HKEY_CURRENT_USER, w!("Environment"), w!("Path"))
}

pub fn read_system_path() -> String {
    read_reg_string(
        HKEY_LOCAL_MACHINE,
        w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
        w!("Path"),
    )
}

pub fn write_user_var(name: &str, value: &str) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, w!("Environment"), None, KEY_SET_VALUE, &mut hkey)
            .ok()
            .map_err(|e| format!("Failed to open HKCU\\Environment: {e}"))?;
        let wide_name = HSTRING::from(name);
        let wide_val: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(wide_val.as_ptr() as *const u8, wide_val.len() * 2);
        let reg_type = if value.contains('%') { REG_EXPAND_SZ } else { REG_SZ };
        let res = RegSetValueExW(hkey, &wide_name, None, reg_type, Some(bytes));
        let _ = RegCloseKey(hkey);
        res.ok()
            .map_err(|e| format!("Failed to set {name}: {e}"))?;
    }
    Ok(())
}

pub fn broadcast_env_change() {
    unsafe {
        let mut _result = 0usize;
        let param = HSTRING::from("Environment");
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(param.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut _result),
        );
    }
}

pub fn apply_profile(profile: &EnvProfile) -> Result<usize, String> {
    let pairs = parse_kv_lines(&profile.vars);
    for (k, v) in &pairs {
        write_user_var(k, v)?;
    }
    broadcast_env_change();
    Ok(pairs.len())
}

pub fn inspect_current_paths() -> Vec<PathEntryInfo> {
    let user = read_user_path();
    let sys = read_system_path();
    inspect_path_entries(&user, &sys, |p| Path::new(&expand_percent_vars(p)).exists())
}

pub fn cleanup_current_user_path() -> Result<usize, String> {
    let user = read_user_path();
    let sys = read_system_path();
    let (cleaned, removed) =
        clean_user_path(&user, &sys, |p| Path::new(&expand_percent_vars(p)).exists());
    if removed > 0 {
        write_user_var("Path", &cleaned)?;
        broadcast_env_change();
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspects_and_cleans_duplicate_and_missing_paths() {
        let sys = r"C:\Windows\System32;C:\Tools\Git\bin";
        let user = r"C:\Tools\Git\bin\;C:\Missing\Dir;C:\Jdk17\bin;C:\JDK17\BIN";
        let items = inspect_path_entries(user, sys, |p| !p.contains("Missing"));
        assert_eq!(items.iter().filter(|i| i.status == PathStatus::Duplicate).count(), 2);
        assert_eq!(items.iter().filter(|i| i.status == PathStatus::Missing).count(), 1);

        let (cleaned, removed) = clean_user_path(user, sys, |p| !p.contains("Missing"));
        assert_eq!(cleaned, r"C:\Jdk17\bin");
        assert_eq!(removed, 3);
    }
}
