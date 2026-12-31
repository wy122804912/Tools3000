//! One native toolbox per portable data directory. The elevated owner only
//! accepts a registered, payload-free request to show the settings page.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::SystemTime;
use windows::{
    core::{HSTRING, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
        },
        System::Threading::CreateMutexW,
        UI::WindowsAndMessaging::{
            FindWindowExW, GetPropW, GetWindowThreadProcessId, IsIconic, PostMessageW,
            GetClassNameW, SetForegroundWindow, SetPropW, ShowWindow, SW_RESTORE,
        },
    },
};

pub struct Instance(HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn root() -> Option<PathBuf> {
    crate::parse_flag_value("--dev-root")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn name(path: &Path) -> HSTRING {
    let mut hash = DefaultHasher::new();
    path.to_string_lossy().to_lowercase().hash(&mut hash);
    format!("Tools3000_DevToolbox_{:016x}", hash.finish()).into()
}

pub fn claim_instance() -> Option<Instance> {
    let key = name(&root()?);
    unsafe {
        let mutex_name = HSTRING::from(format!("Local\\{}", key.to_string_lossy()));
        let instance = Instance(CreateMutexW(None, false, &mutex_name).ok()?);
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(instance);
        }
        // A second hotkey can arrive while the first window is still loading fonts.
        for _ in 0..50 {
            let mut prev = HWND::default();
            while let Ok(hwnd) = FindWindowExW(None, Some(prev), PCWSTR::null(), PCWSTR::null()) {
                if !GetPropW(hwnd, &key).is_invalid() {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    return None;
                }
                prev = hwnd;
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    None
}

pub(super) fn owner(pid: u32) -> Option<HWND> {
    let mut prev = HWND::default();
    unsafe {
        while let Ok(hwnd) =
            FindWindowExW(None, Some(prev), PCWSTR::null(), PCWSTR::null())
        {
            let mut id = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut id));
            if id == pid {
                // Rust 主程序为窗口类加入用户命名空间和角色前缀。
                let mut class = [0u16; 256];
                let len = GetClassNameW(hwnd, &mut class);
                if len > 0 && String::from_utf16_lossy(&class[..len as usize]).ends_with("_MessageWindow") {
                    return Some(hwnd);
                }
            }
            prev = hwnd;
        }
    }
    None
}

pub(super) fn settings(pid: u32) -> bool {
    let Some(hwnd) = owner(pid) else { return false };
    unsafe {
        // t3k-app::constants::{WM_TOOLS3000_ACTIVATE, ACTIVATE_ACTION_SHOW_SETTINGS}
        PostMessageW(Some(hwnd), 0x8000 + 101, WPARAM(1), LPARAM(0)).is_ok()
    }
}

pub fn open(dark: bool, accent: String, cx: &mut App) {
    let Some(root) = root() else {
        cx.quit();
        return;
    };
    let pid = crate::parse_flag_value("--dev-owner")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // The standalone process has no managed host backdrop. Use an opaque
    // base so a dark workspace also stays legible on a light Windows desktop.
    crate::set_current_surface_material(crate::SurfaceMaterial::Solid);
    let title = format!("Tools3000 · {}", tr("开发工具箱"));
    let (width, height) = cx
        .primary_display()
        .map(|d| {
            let s = d.bounds().size;
            (
                (f32::from(s.width) - 80.).clamp(780., 1140.),
                (f32::from(s.height) - 100.).clamp(480., 740.),
            )
        })
        .unwrap_or((1080., 680.));
    let opts = crate::window_shell::build_app_window_options(&title, width, height, 760., 460., cx);
    let key = name(&root);
    cx.on_window_closed(|cx, _| cx.quit()).detach();
    let task = gpui_kit::open_window(opts, cx, move |w, cx| {
        crate::apply_gpui_theme(dark, &accent, Some(w), cx);
        cx.new(|cx| Toolbox::new(root, pid, dark, accent, w, cx))
    });
    cx.spawn(async move |cx| {
        if task.await.is_err() {
            let _ = cx.update(|cx| cx.quit());
            return;
        }
        if let Some(hwnd) = crate::window_shell::find_own_window_by_title(&title) {
            unsafe {
                let _ = SetPropW(hwnd, &key, Some(HANDLE(1usize as _)));
            }
            crate::window_shell::sync_own_window_backdrop_by_title(
                &title,
                dark,
                crate::SurfaceMaterial::Solid,
            );
            crate::window_shell::reveal_and_focus_own_window(&title);
        }
    })
    .detach();
}

pub(super) struct Config {
    pub enabled: bool,
    disabled: Vec<Tool>,
    pub limits: [Limits; 2],
    pub theme: String,
    pub accent: String,
    pub language: String,
}

#[cfg(test)]
#[test]
fn toolbox_switches_cover_schema_and_allow_empty() {
    let mut value = serde_json::json!({"dev_toolbox":{}});
    let initial = Config::parse(&value);
    for &(tool, key, _) in TOOLS {
        assert!(initial.allows(tool));
        assert!(tools3000_settings_model::schema::SETTINGS_SCHEMA.iter()
            .any(|d| d.domain == "dev_toolbox" && d.field_path == key && d.default_json == "true"));
        value["dev_toolbox"][key] = false.into();
        assert!(!Config::parse(&value).allows(tool));
    }
    assert_eq!(Config::parse(&value).first_tool(), None);
    value["dev_toolbox"]["toolTableEnabled"] = true.into();
    assert_eq!(Config::parse(&value).first_tool(), Some(Tool::Table));
}

pub(super) const TOOLS: &[(Tool, &str, &str)] = &[
        (Tool::Json, "toolJsonEnabled", "file-code-2"),
        (Tool::Table, "toolTableEnabled", "layout-grid"),
        (Tool::Diff, "toolDiffEnabled", "columns-2"),
        (Tool::Curl, "toolCurlEnabled", "terminal"),
        (Tool::Cron, "toolCronEnabled", "calendar-clock"),
        (Tool::Regex, "toolRegexEnabled", "regex"),
        (Tool::BackendConvert, "toolBackendConvertEnabled", "arrow-left-right"),
        (Tool::Calculator, "toolCalculatorEnabled", "calculator"),
        (Tool::Statistics, "toolStatisticsEnabled", "chart-column"),
        (Tool::Delimiter, "toolDelimiterEnabled", "columns-3"),
        (Tool::Sets, "toolSetsEnabled", "layers"),
        (Tool::Text, "toolTextEnabled", "binary"),
        (Tool::Time, "toolTimeEnabled", "clock"),
        (Tool::Image, "toolImageEnabled", "image"),
        (Tool::Qr, "toolQrEnabled", "layout-grid"),
        (Tool::Token, "toolTokenEnabled", "shield"),
        (Tool::Password, "toolPasswordEnabled", "lock"),
        (Tool::Hosts, "toolHostsEnabled", "globe"),
        (Tool::Env, "toolEnvEnabled", "sliders-horizontal"),
];

impl Config {
    pub fn allows(&self, tool: Tool) -> bool {
        !self.disabled.contains(&tool)
    }

    pub fn first_tool(&self) -> Option<Tool> {
        TOOLS.iter().map(|entry| entry.0).find(|tool| self.allows(*tool))
    }

    pub fn parse(val: &serde_json::Value) -> Self {
        let obj = &val["dev_toolbox"];
        let limits = |prefix: &str| {
            let num = |key: &str, max, default| {
                obj[format!("{prefix}{key}")]
                    .as_u64()
                    .filter(|n| (1..=max).contains(n))
                    .unwrap_or(default)
            };
            Limits {
                enabled: obj[format!("{prefix}HistoryEnabled")]
                    .as_bool()
                    .unwrap_or(true),
                max_days: num("MaxDays", 3650, 90) as u32,
                max_items: num("MaxItems", 5000, 500) as usize,
                max_mib: num("MaxMiB", 2048, 100),
            }
        };
        let general = |k: &str| val["general"][k].as_str().unwrap_or("").to_owned();
        Self {
            enabled: val["plugins"]["dev_toolbox"]["enabled"]
                .as_bool()
                .or_else(|| obj["enabled"].as_bool())
                .unwrap_or(false),
            disabled: TOOLS.iter().filter_map(|&(tool, key, _)| {
                (obj[key].as_bool() == Some(false)).then_some(tool)
            }).collect(),
            limits: [limits("json"), limits("codec")],
            theme: general("theme"),
            accent: general("accentColor"),
            language: general("language"),
        }
    }

    pub fn read(root: &Path, stamp: &mut Option<SystemTime>) -> Option<Self> {
        let file = root.join("config/config.json");
        let modified = fs::metadata(&file).ok()?.modified().ok()?;
        if Some(modified) == *stamp {
            return None;
        }
        let text = fs::read_to_string(file).ok()?;
        let val = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        *stamp = Some(modified);
        Some(Self::parse(&val))
    }
}
