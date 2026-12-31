use super::*;
use std::{net::Ipv4Addr, os::windows::ffi::OsStringExt};
use windows::{
    Win32::{
        Graphics::Gdi::*,
        NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
        System::Shutdown::LockWorkStation,
        UI::{
            Controls::Dialogs::*,
            Input::KeyboardAndMouse::*,
            Shell::ShellExecuteW,
            WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL},
        },
    },
    core::{PCWSTR, PWSTR},
};

pub(super) fn hosts() -> Vec<String> {
    let mut ips = vec![];
    // Windows supplies a linked list inside the caller-owned, aligned allocation.
    unsafe {
        let mut size = 16384u32;
        for _ in 0..3 {
            if size > 4 * 1024 * 1024 {
                break;
            }
            let mut storage = vec![0u64; (size as usize).div_ceil(8)];
            let mut current = storage.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            let result = GetAdaptersAddresses(
                AF_INET.0 as u32,
                GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST,
                None,
                Some(current),
                &mut size,
            );
            if result == 111 {
                continue;
            }
            if result != 0 {
                break;
            }
            while let Some(adapter) = current.as_ref() {
                current = adapter.Next;
                if adapter.OperStatus != IfOperStatusUp {
                    continue;
                }
                let description = adapter
                    .Description
                    .to_string()
                    .unwrap_or_default()
                    .to_lowercase();
                if ["virtualbox", "vmware", "hyper-v", "wsl", "docker"]
                    .iter()
                    .any(|v| description.contains(v))
                {
                    continue;
                }
                let mut unicast = adapter.FirstUnicastAddress;
                while let Some(addr) = unicast.as_ref() {
                    unicast = addr.Next;
                    if addr.Address.iSockaddrLength < size_of::<SOCKADDR_IN>() as i32 {
                        continue;
                    }
                    if let Some(v4) = addr.Address.lpSockaddr.cast::<SOCKADDR_IN>().as_ref()
                        && v4.sin_family == AF_INET
                    {
                        let ip = Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes());
                        if !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() {
                            ips.push(ip)
                        }
                    }
                }
            }
            break;
        }
    }
    ips.sort_unstable_by_key(|ip| (!ip.is_private(), *ip));
    ips.dedup();
    ips.into_iter().map(|ip| ip.to_string()).collect()
}
pub(super) fn reserved(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONOUT$" | "CONIN$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}
pub(super) fn pick_file() -> Option<PathBuf> {
    let mut file = vec![0u16; 32768];
    let mut dlg = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dlg) }.as_bool() {
        Some(std::ffi::OsString::from_wide(&file[..file.iter().position(|&x| x == 0)?]).into())
    } else {
        None
    }
}
pub(super) fn open(target: &str) -> bool {
    let wide: Vec<u16> = target.encode_utf16().chain([0]).collect();
    unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
        .0 as usize
            > 32
    }
}
fn allowed(raw: &str) -> bool {
    if raw.len() > 4096
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '\\' | '"' | '<' | '>'))
    {
        return false;
    }
    let Some((prefix, body)) = raw.split_once("://") else {
        return false;
    };
    if !matches!(prefix.to_ascii_lowercase().as_str(), "http" | "https")
        || body.starts_with('/')
        || body
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .contains('@')
    {
        return false;
    }
    url::Url::parse(raw)
        .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none())
}
pub(super) fn open_url(raw: &str) -> bool {
    let url = raw.trim();
    allowed(url) && open(url)
}
pub(super) fn remote(action: &str) -> bool {
    let vk = match action {
        "lock_screen" => return unsafe { LockWorkStation().is_ok() },
        "media_play_pause" => VK_MEDIA_PLAY_PAUSE,
        "media_prev" => VK_MEDIA_PREV_TRACK,
        "media_next" => VK_MEDIA_NEXT_TRACK,
        "volume_down" => VK_VOLUME_DOWN,
        "volume_up" => VK_VOLUME_UP,
        "volume_mute" => VK_VOLUME_MUTE,
        "slide_prev" => VK_PRIOR,
        "slide_next" => VK_NEXT,
        "esc" => VK_ESCAPE,
        _ => return false,
    };
    let make = |dw_flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: dw_flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[make(KEYBD_EVENT_FLAGS(0)), make(KEYEVENTF_KEYUP)],
            size_of::<INPUT>() as i32,
        ) == 2
    }
}
pub(super) fn capture() -> io::Result<Vec<u8>> {
    let bad = io::ErrorKind::Other;
    // Copy primary display pixels and release GDI resources before PNG encoding.
    let (width, height, mut buf) = unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN);
        let h = GetSystemMetrics(SM_CYSCREEN);
        if w <= 0 || h <= 0 || w as i64 * h as i64 > 64 * 1024 * 1024 {
            return Err(bad.into());
        }
        let mut data = vec![0u8; w as usize * h as usize * 4];
        let dc = GetDC(None);
        if dc.is_invalid() {
            return Err(bad.into());
        }
        let mem = CreateCompatibleDC(Some(dc));
        let bmp = CreateCompatibleBitmap(dc, w, h);
        let mut ok = false;
        if !bmp.is_invalid() && !mem.is_invalid() {
            let old = SelectObject(mem, bmp.into());
            let copied = BitBlt(mem, 0, 0, w, h, Some(dc), 0, 0, SRCCOPY).is_ok();
            SelectObject(mem, old);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            ok = copied
                && GetDIBits(
                    dc,
                    bmp,
                    0,
                    h as u32,
                    Some(data.as_mut_ptr().cast()),
                    &mut info,
                    DIB_RGB_COLORS,
                ) == h;
        }
        if !bmp.is_invalid() {
            let _ = DeleteObject(bmp.into());
        }
        if !mem.is_invalid() {
            let _ = DeleteDC(mem);
        }
        ReleaseDC(None, dc);
        if !ok {
            return Err(bad.into());
        }
        (w as u32, h as u32, data)
    };
    for pixel in buf.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255
    }
    clipboard_win32::encode_rgba_to_png(width, height, &buf).ok_or_else(|| bad.into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_only() {
        assert!(allowed("https://example.org/path?x=1#top"));
        for raw in [
            "file:///d:/test",
            "https://user@example.org",
            "http://",
            "https:\\example.org",
            "https://a/\0",
        ] {
            assert!(!allowed(raw))
        }
    }
}
