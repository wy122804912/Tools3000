//! Hosts multi-environment profile manager with managed block isolation and silent flushdns.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

pub const MANAGED_BEGIN: &str = "# >>> Tools3000 Hosts Managed >>>";
pub const MANAGED_END: &str = "# <<< Tools3000 Hosts Managed <<<";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostGroup {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub entries: String,
}

impl Default for HostGroup {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: false,
            entries: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostsStore {
    pub groups: Vec<HostGroup>,
}

impl Default for HostsStore {
    fn default() -> Self {
        Self {
            groups: vec![
                HostGroup {
                    id: "dev".to_string(),
                    name: "dev".to_string(),
                    enabled: false,
                    entries: "# 127.0.0.1 api.dev.local".to_string(),
                },
                HostGroup {
                    id: "test".to_string(),
                    name: "test".to_string(),
                    enabled: false,
                    entries: "# 127.0.0.1 api.test.local".to_string(),
                },
                HostGroup {
                    id: "formal".to_string(),
                    name: "formal".to_string(),
                    enabled: false,
                    entries: "# 127.0.0.1 api.formal.local".to_string(),
                },
            ],
        }
    }
}

pub fn store_path(root: &Path) -> PathBuf {
    root.join("dev_toolbox").join("hosts_profiles.json")
}

pub fn load_store(root: &Path) -> HostsStore {
    fs::read(store_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice::<HostsStore>(&b).ok())
        .filter(|s| !s.groups.is_empty())
        .unwrap_or_default()
}

pub fn save_store(root: &Path, store: &HostsStore) -> Result<(), String> {
    let path = store_path(root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
    fs::write(path, data).map_err(|e| e.to_string())
}

pub fn system_hosts_path() -> PathBuf {
    let windir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    windir.join("System32").join("drivers").join("etc").join("hosts")
}

pub fn build_managed_block(groups: &[HostGroup]) -> String {
    let mut lines = Vec::new();
    for g in groups {
        if !g.enabled {
            continue;
        }
        let body: Vec<&str> = g
            .entries
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        if body.is_empty() {
            continue;
        }
        lines.push(format!("# [{}]", g.name));
        for l in body {
            lines.push(l.to_string());
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("{MANAGED_BEGIN}\n{}\n{MANAGED_END}", lines.join("\n"))
    }
}

pub fn merge_hosts_content(existing: &str, groups: &[HostGroup]) -> String {
    let eol = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let mut preserved = Vec::new();
    let mut in_block = false;
    for line in existing.lines() {
        if line.trim() == MANAGED_BEGIN {
            in_block = true;
            continue;
        }
        if line.trim() == MANAGED_END {
            in_block = false;
            continue;
        }
        if !in_block {
            preserved.push(line);
        }
    }
    while preserved.last().is_some_and(|l| l.trim().is_empty()) {
        preserved.pop();
    }
    let block = build_managed_block(groups);
    let mut out = preserved.join(eol);
    if !block.is_empty() {
        if !out.is_empty() {
            out.push_str(eol);
            out.push_str(eol);
        }
        out.push_str(&block.replace('\n', eol));
    }
    if !out.is_empty() {
        out.push_str(eol);
    }
    out
}

pub fn apply_to_system_hosts(groups: &[HostGroup]) -> Result<String, String> {
    let path = system_hosts_path();
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let merged = merge_hosts_content(&existing, groups);
    fs::write(&path, merged.as_bytes()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            "Permission denied writing system hosts (run as Administrator or copy the managed block)".to_string()
        } else {
            format!("Failed to write hosts: {e}")
        }
    })?;
    let flush_ok = flush_dns();
    Ok(if flush_ok {
        "Applied and flushed DNS".to_string()
    } else {
        "Applied (flushdns returned non-zero)".to_string()
    })
}

pub fn flush_dns() -> bool {
    Command::new("ipconfig")
        .arg("/flushdns")
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_clears_managed_block_without_touching_system_lines() {
        let base = "127.0.0.1 localhost\n# custom keep\n10.0.0.1 keep.local\n";
        let groups = vec![
            HostGroup {
                id: "dev".into(),
                name: "dev".into(),
                enabled: true,
                entries: "127.0.0.1 a.dev.local\n127.0.0.1 b.dev.local".into(),
            },
            HostGroup {
                id: "test".into(),
                name: "test".into(),
                enabled: false,
                entries: "10.0.0.2 a.test.local".into(),
            },
        ];
        let merged = merge_hosts_content(base, &groups);
        assert!(merged.contains("10.0.0.1 keep.local"));
        assert!(merged.contains("127.0.0.1 a.dev.local"));
        assert!(!merged.contains("a.test.local"));
        assert!(merged.contains(MANAGED_BEGIN));
        assert!(merged.contains(MANAGED_END));

        let disabled = vec![HostGroup {
            enabled: false,
            ..groups[0].clone()
        }];
        let restored = merge_hosts_content(&merged, &disabled);
        assert!(restored.contains("10.0.0.1 keep.local"));
        assert!(!restored.contains("a.dev.local"));
        assert!(!restored.contains(MANAGED_BEGIN));
    }
}
