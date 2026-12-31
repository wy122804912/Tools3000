//! Match the host's data directory even when a helper is launched directly.
use std::path::{Path, PathBuf};

fn resolve(override_dir: Option<PathBuf>, exe_dir: Option<&Path>, local: Option<PathBuf>) -> PathBuf {
    if let Some(root) = override_dir.filter(|p| p.is_absolute()) {
        return root;
    }
    if let Some(dir) = exe_dir {
        for name in [".tools3000", "data", "portable_data"] {
            let root = dir.join(name);
            if root.is_dir() {
                return root;
            }
        }
        if dir.join("portable.flag").is_file() && !dir.join("unins000.exe").exists() {
            return dir.join("data");
        }
    }
    local.unwrap_or_else(std::env::temp_dir).join("Tools3000")
}

pub fn app_data_root() -> PathBuf {
    let exe = std::env::current_exe().ok();
    resolve(
        std::env::var_os("TOOLS3000_DATA_ROOT").map(PathBuf::from),
        exe.as_deref().and_then(Path::parent),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_root_precedence_and_installed_fallback() {
        let dir = std::env::temp_dir().join(format!("t3k-roots-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let root = |value| resolve(value, Some(&dir), Some(dir.join("local")));
        assert_eq!(root(None), dir.join("local/Tools3000"));
        std::fs::write(dir.join("portable.flag"), []).unwrap();
        assert_eq!(root(None), dir.join("data"));
        std::fs::write(dir.join("unins000.exe"), []).unwrap();
        assert_eq!(root(None), dir.join("local/Tools3000"));
        for name in ["portable_data", "data", ".tools3000"] {
            std::fs::create_dir(dir.join(name)).unwrap();
            assert_eq!(root(Some("relative".into())), dir.join(name));
        }
        assert_eq!(root(Some(dir.join("explicit"))), dir.join("explicit"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
