//! Local-only cURL environment variable profiles (`{{KEY}}` substitution at send time).
//! Stored outside history and sync so tokens never leak into snapshots.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct CurlEnvProfile {
    pub id: String,
    pub name: String,
    pub vars: String,
}

impl Default for CurlEnvProfile {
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
pub struct CurlEnvStore {
    pub active_id: String,
    pub profiles: Vec<CurlEnvProfile>,
}

impl Default for CurlEnvStore {
    fn default() -> Self {
        Self {
            active_id: String::new(),
            profiles: vec![
                CurlEnvProfile {
                    id: "local".into(),
                    name: "local".into(),
                    vars: "host=http://127.0.0.1:8080\ntoken=".into(),
                },
                CurlEnvProfile {
                    id: "test".into(),
                    name: "test".into(),
                    vars: "host=https://api-test.example.com\ntoken=".into(),
                },
            ],
        }
    }
}

pub fn store_path(root: &Path) -> PathBuf {
    root.join("dev_toolbox").join("curl_envs.json")
}

pub fn load_store(root: &Path) -> CurlEnvStore {
    fs::read(store_path(root))
        .ok()
        .and_then(|b| serde_json::from_slice::<CurlEnvStore>(&b).ok())
        .unwrap_or_default()
}

pub fn save_store(root: &Path, store: &CurlEnvStore) -> Result<(), String> {
    let path = store_path(root);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let data = serde_json::to_vec_pretty(store).map_err(|e| e.to_string())?;
    fs::write(path, data).map_err(|e| e.to_string())
}

pub fn expand_placeholders(command: &str, vars_text: &str) -> String {
    if !command.contains("{{") || vars_text.trim().is_empty() {
        return command.to_string();
    }
    let mut map: HashMap<String, String> = HashMap::new();
    for line in vars_text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), v.trim().to_string());
            }
        }
    }
    if map.is_empty() {
        return command.to_string();
    }
    let mut out = command.to_string();
    for (k, v) in map {
        let needle = format!("{{{{{k}}}}}");
        if out.contains(&needle) {
            out = out.replace(&needle, &v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_only_defined_placeholders() {
        let cmd = "curl {{host}}/api/user -H \"Authorization: Bearer {{token}}\" -d '{{keep}}'";
        let expanded = expand_placeholders(cmd, "host=http://localhost:8080\ntoken=abc123");
        assert!(expanded.contains("http://localhost:8080/api/user"));
        assert!(expanded.contains("Bearer abc123"));
        assert!(expanded.contains("{{keep}}"));
    }
}
