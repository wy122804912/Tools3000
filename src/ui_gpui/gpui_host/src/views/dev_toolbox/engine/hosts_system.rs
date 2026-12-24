//! System hosts editor. Only the confirmed save may request elevation.
use super::merge_hosts_content;
use super::HostGroup;
use crate::i18n::tr_zh_str as tr;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
            WAIT_OBJECT_0,
        },
        Storage::FileSystem::{
            ReplaceFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            REPLACE_FILE_FLAGS,
        },
        System::{
            Memory::{
                CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
                FILE_MAP_READ, FILE_MAP_WRITE, PAGE_READWRITE,
            },
            SystemInformation::GetSystemDirectoryW,
            Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
        },
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
            WindowsAndMessaging::{
                MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO,
            },
        },
    },
};

const MAX: usize = 4 * 1024 * 1024;
const CONFLICT: &str = "Hosts 已在外部修改，请重新载入";
const INVALID: &str = "Hosts 仅支持 UTF-8 或 ASCII 文本";
const FAILED: &str = "保存失败或已取消";
const SWITCH: &str = "--tools3000-save-hosts=";
const SIZE: usize = MAX * 2 + 8;

fn system_dir() -> PathBuf {
    let mut path = [0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if n == 0 || n >= path.len() {
        return PathBuf::from(r"C:\Windows\System32");
    }
    PathBuf::from(String::from_utf16_lossy(&path[..n]))
}
pub fn system_hosts_path() -> PathBuf {
    system_dir().join(r"drivers\etc\hosts")
}
fn checked_path(path: &Path) -> io::Result<()> {
    for p in path.ancestors().take(4) {
        let meta = fs::symlink_metadata(p)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || (p == path && !meta.is_file())
        {
            return Err(io::Error::other("Unsupported hosts file path"));
        }
    }
    Ok(())
}
fn read_at(path: &Path) -> io::Result<String> {
    checked_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut bytes = Vec::new();
    file.take((MAX + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX {
        return Err(io::Error::other("hosts > 4 MiB"));
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|s| !s.contains('\0'))
        .ok_or_else(|| io::Error::other(tr(INVALID)))
}
pub fn read_system() -> Result<String, String> {
    read_at(&system_hosts_path()).map_err(|e| e.to_string())
}
pub fn editor_text(original: &str) -> String {
    original
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
}
fn with_original_format(original: &str, edited: &str) -> String {
    let mut text = editor_text(edited);
    if original.contains("\r\n") {
        text = text.replace('\n', "\r\n");
    }
    if original.starts_with('\u{feff}') {
        text.insert(0, '\u{feff}');
    }
    text
}
fn nonce() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("RNG"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}
fn replace_at(path: &Path, old: &str, new: &str, id: &str) -> io::Result<()> {
    if new.len() > MAX || new.contains('\0') || old.len() > MAX {
        return Err(io::Error::other("Invalid hosts content (4 MiB max)"));
    }
    let check = || {
        if read_at(path)? != old {
            return Err(io::Error::other(tr(CONFLICT)));
        }
        Ok(())
    };
    check()?;
    let backup = path.with_extension(format!("{id}.bak"));
    let stage = path.with_extension(format!("{id}.tmp"));
    if backup.try_exists()? {
        return Err(io::Error::other("Backup already exists"));
    }
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let result = (|| {
        f.write_all(new.as_bytes())?;
        f.sync_all()?;
        drop(f);
        check()?;
        checked_path(&stage)?;
        unsafe {
            ReplaceFileW(
                &HSTRING::from(path.as_os_str()),
                &HSTRING::from(stage.as_os_str()),
                &HSTRING::from(backup.as_os_str()),
                REPLACE_FILE_FLAGS(0),
                None,
                None,
            )
        }
        .map_err(|err| io::Error::from_raw_os_error((err.code().0 & 0xffff) as i32))
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

// Exchange only bytes in a bounded, per-session mapping. No path, script or
// command can be supplied to the elevated helper.
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
fn mapping(id: &str) -> HSTRING {
    HSTRING::from(format!(r"Local\Tools3000_Hosts_{id}"))
}
fn elevate(old: &str, new: &str, id: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = HSTRING::from(exe.as_os_str());
    let args = HSTRING::from(format!("{SWITCH}{id}"));
    let err = |e: windows::core::Error| e.to_string();
    unsafe {
        let map = Owned(
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                SIZE as u32,
                &mapping(id),
            )
            .map_err(err)?,
        );
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(tr(FAILED));
        }
        let view = MapViewOfFile(map.0, FILE_MAP_WRITE, 0, 0, SIZE);
        if view.Value.is_null() {
            return Err(tr(FAILED));
        }
        let out = std::slice::from_raw_parts_mut(view.Value.cast::<u8>(), SIZE);
        out[..4].copy_from_slice(&(old.len() as u32).to_le_bytes());
        out[4..8].copy_from_slice(&(new.len() as u32).to_le_bytes());
        out[8..8 + old.len()].copy_from_slice(old.as_bytes());
        out[8 + MAX..8 + MAX + new.len()].copy_from_slice(new.as_bytes());
        UnmapViewOfFile(view).map_err(err)?;
        let mut sh = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            ..Default::default()
        };
        ShellExecuteExW(&mut sh).map_err(err)?;
        let process = Owned(sh.hProcess);
        if WaitForSingleObject(process.0, INFINITE) != WAIT_OBJECT_0 {
            return Err(tr(FAILED));
        }
        let mut code = 1;
        GetExitCodeProcess(process.0, &mut code).map_err(err)?;
        match code {
            0 => Ok(()),
            2 => Err(tr(CONFLICT)),
            _ => Err(tr(FAILED)),
        }
    }
}
fn unpack(input: &[u8]) -> Option<(&str, &str)> {
    let a = u32::from_le_bytes(input.get(..4)?.try_into().ok()?) as usize;
    let b = u32::from_le_bytes(input.get(4..8)?.try_into().ok()?) as usize;
    if a > MAX || b > MAX {
        return None;
    }
    Some((
        std::str::from_utf8(input.get(8..8 + a)?).ok()?,
        std::str::from_utf8(input.get(8 + MAX..8 + MAX + b)?).ok()?,
    ))
}
pub fn hosts_save_helper() -> Option<i32> {
    let arg = std::env::args().nth(1)?;
    let id = arg.strip_prefix(SWITCH)?;
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Some(1);
    }
    let mut copy = vec![0u8; SIZE];
    unsafe {
        let Ok(handle) = OpenFileMappingW(FILE_MAP_READ.0, false, &mapping(id)) else {
            return Some(1);
        };
        let map = Owned(handle);
        let view = MapViewOfFile(map.0, FILE_MAP_READ, 0, 0, SIZE);
        if view.Value.is_null() {
            return Some(1);
        }
        std::ptr::copy_nonoverlapping(view.Value.cast::<u8>(), copy.as_mut_ptr(), SIZE);
        let _ = UnmapViewOfFile(view);
    }
    let Some((old, new)) = unpack(&copy) else {
        return Some(1);
    };
    let path = system_hosts_path();
    if read_at(&path).as_deref().ok() != Some(old) {
        return Some(2);
    }
    let prompt = HSTRING::from(format!("{}\n{}", tr("确认覆盖并备份"), path.display()));
    if unsafe {
        MessageBoxW(
            None,
            &prompt,
            w!("Tools3000 · Hosts"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        )
    } != IDYES
    {
        return Some(1);
    }
    Some(if replace_at(&path, old, new, id).is_ok() {
        0
    } else {
        1
    })
}

pub fn save_system(old: &str, edited: &str) -> Result<(String, String), String> {
    let new = with_original_format(old, edited);
    let path = system_hosts_path();
    if new == old && read_system()? == old {
        return Ok((new, tr("已保存")));
    }
    let id = nonce().map_err(|e| e.to_string())?;
    match replace_at(&path, old, &new, &id) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => elevate(old, &new, &id)?,
        Err(e) => return Err(e.to_string()),
        Ok(()) => {}
    }
    if read_system()? != new {
        return Err(tr(CONFLICT));
    }
    let flush = Command::new(system_dir().join("ipconfig.exe"))
        .arg("/flushdns")
        .creation_flags(0x0800_0000)
        .status()
        .is_ok_and(|s| s.success());
    let status = if flush {
        tr("已保存")
    } else {
        format!("{} · {}", tr("已保存"), tr("刷新 DNS 失败"))
    };
    Ok((new, format!("{} · hosts.{}.bak", status, id)))
}
pub fn apply_to_system_hosts(groups: &[HostGroup]) -> Result<(String, String), String> {
    let existing = read_system()?;
    let source = editor_text(&existing);
    let mut inside = false;
    for l in source.lines() {
        match l.trim() {
            super::MANAGED_BEGIN if !inside => inside = true,
            super::MANAGED_END if inside => inside = false,
            super::MANAGED_BEGIN | super::MANAGED_END => return Err(tr(FAILED)),
            _ => {}
        }
    }
    if inside {
        return Err(tr(FAILED));
    }
    save_system(&existing, &merge_hosts_content(&source, groups))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hosts_draft_format_and_length_guards() {
        let old = "\u{feff}# original\r\n";
        assert_eq!(
            with_original_format(old, "# changed\n"),
            "\u{feff}# changed\r\n"
        );
        assert_eq!(with_original_format("a\n", "b\n"), "b\n");
        assert!(unpack(&[255; 8]).is_none());
    }
    #[test]
    fn hosts_backup_and_conflict() {
        let dir = std::env::temp_dir().join(nonce().unwrap());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("hosts");
        fs::write(&path, "before").unwrap();
        assert!(replace_at(&path, "stale", "after", "test").is_err());
        assert_eq!(read_at(&path).unwrap(), "before");
        replace_at(&path, "before", "after", "test").unwrap();
        assert_eq!(read_at(&path).unwrap(), "after");
        let backup = dir.join("hosts.test.bak");
        assert_eq!(fs::read(&backup).unwrap(), b"before");
        fs::remove_file(backup).unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
