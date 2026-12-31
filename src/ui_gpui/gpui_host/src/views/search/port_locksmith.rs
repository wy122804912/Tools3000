//! Read-only local Windows port ownership for the port: search filter.
use super::{Context, Instant, SearchAppView, SearchHit, parse_hit_from_json};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    mem::size_of,
    path::Path,
};
use windows::{
    Win32::{
        Foundation::ERROR_INSUFFICIENT_BUFFER,
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_LISTEN, MIB_TCP6ROW_OWNER_PID,
            MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDPROW_OWNER_PID,
            TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
        },
        Networking::WinSock::{AF_INET, AF_INET6},
        System::Threading::{
            OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    core::{Owned, PWSTR},
};
const PREFIX: &str = "t3k-local-port://";

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
struct Socket {
    pid: u32,
    port: u16,
    proto: &'static str,
    listening: bool,
}

pub(super) fn filter(query: &str) -> Option<&str> {
    query
        .get(..5)?
        .eq_ignore_ascii_case("port:")
        .then(|| query[5..].trim())
}

fn read_table(mut load: impl FnMut(Option<*mut c_void>, &mut u32) -> u32) -> Vec<u32> {
    let mut bytes = 0;
    let mut words: Vec<u32> = vec![];
    for _ in 0..4 {
        let ptr = (!words.is_empty()).then(|| words.as_mut_ptr().cast());
        match load(ptr, &mut bytes) {
            0 => return words,
            n if n == ERROR_INSUFFICIENT_BUFFER.0 && (4..=16 * 1024 * 1024).contains(&bytes) => {
                words.resize((bytes as usize).div_ceil(4), 0)
            }
            _ => break,
        }
    }
    vec![]
}

fn snapshot() -> Vec<Socket> {
    let mut out = vec![];
    // Each IP Helper table is a DWORD count followed by native 4-byte-aligned
    // rows. The four structures contain only integers and byte arrays.
    macro_rules! table {
        ($api:ident,$family:ident,$kind:ident,$row:ty,$proto:literal,$listen:expr) => {
            let words = read_table(|ptr, len| unsafe {
                $api(ptr, len, false, u32::from($family.0), $kind, 0)
            });
            if let Some((&count, data)) = words.split_first() {
                let max = data.len() * size_of::<u32>() / size_of::<$row>();
                if count as usize <= max {
                    for i in 0..count as usize {
                        let r = unsafe { data.as_ptr().cast::<$row>().add(i).read_unaligned() };
                        let port = u16::from_be(r.dwLocalPort as u16);
                        if port > 0 {
                            out.push(Socket {
                                pid: r.dwOwningPid,
                                port,
                                proto: $proto,
                                listening: ($listen)(r),
                            });
                        }
                    }
                }
            }
        };
    }
    table!(
        GetExtendedTcpTable,
        AF_INET,
        TCP_TABLE_OWNER_PID_ALL,
        MIB_TCPROW_OWNER_PID,
        "TCP",
        |r: MIB_TCPROW_OWNER_PID| r.dwState == MIB_TCP_STATE_LISTEN.0 as u32
    );
    table!(
        GetExtendedTcpTable,
        AF_INET6,
        TCP_TABLE_OWNER_PID_ALL,
        MIB_TCP6ROW_OWNER_PID,
        "TCP6",
        |r: MIB_TCP6ROW_OWNER_PID| r.dwState == MIB_TCP_STATE_LISTEN.0 as u32
    );
    table!(
        GetExtendedUdpTable,
        AF_INET,
        UDP_TABLE_OWNER_PID,
        MIB_UDPROW_OWNER_PID,
        "UDP",
        |_| true
    );
    table!(
        GetExtendedUdpTable,
        AF_INET6,
        UDP_TABLE_OWNER_PID,
        MIB_UDP6ROW_OWNER_PID,
        "UDP6",
        |_| true
    );
    out.sort_unstable_by_key(|s| (!s.listening, s.port, s.pid, s.proto));
    out
}

fn process(pid: u32) -> Option<String> {
    unsafe {
        let h = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        QueryFullProcessImageNameW(
            *h,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
        Some(String::from_utf16_lossy(&path[..len as usize]))
    }
}

fn query(f: &str) -> Vec<SearchHit> {
    let f = f.to_lowercase();
    let numeric = !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit());
    let port = f.parse::<u16>().ok();
    let mut seen = HashSet::new();
    let mut cache = HashMap::new();
    snapshot().into_iter().filter_map(|s|{
  if (f.is_empty()&&!s.listening)||(numeric&&port!=Some(s.port))||!seen.insert((s.pid,s.port,s.proto)){return None}
  let exe=cache.entry(s.pid).or_insert_with(||process(s.pid).unwrap_or_default());
  let name=Path::new(exe.as_str()).file_name().and_then(|n|n.to_str()).unwrap_or("—");
  let title=format!(":{} [{}] · {} (PID {})",s.port,s.proto,name,s.pid);
  if !numeric&&!f.is_empty()&&!title.to_lowercase().contains(&f)&&!exe.to_lowercase().contains(&f){return None}
  let key=format!("{PREFIX}{}/{}/{}/",s.pid,s.port,s.proto);
  parse_hit_from_json(&json!({"name":title,"path":key,"dir":exe,"type":"command","resultType":"command","commandHint":exe}))
 }).take(100).collect()
}

impl SearchAppView {
    pub(super) fn search_local_ports(&mut self, f: &str, cx: &mut Context<Self>) {
        self.close_active_viewport_session();
        self.results.clear();
        self.service_initializing = false;
        self.searching = true;
        self.selected_idx = None;
        self.error_banner = None;
        self.vscroll_row_pos = 0.0;
        self.var_vscroll_px = 0.0;
        let seq = self.query_seq;
        let f = f.to_string();
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let hits = cx
                .background_executor()
                .spawn(async move { query(&f) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.query_seq != seq {
                    return;
                }
                view.results = hits;
                view.elapsed_ms = started.elapsed().as_millis() as u64;
                view.searching = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn open_local_port(&mut self, hit: &SearchHit, cx: &mut Context<Self>) -> bool {
        if !hit.path.starts_with(PREFIX) {
            return false;
        }
        if let Some(pid) = hit
            .path
            .strip_prefix(PREFIX)
            .and_then(|s| s.split('/').next())
            .and_then(|n| n.parse::<u32>().ok())
        {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(pid.to_string()));
            self.action_notice = Some(format!("PID {pid} · {}", crate::i18n::tr_zh_str("已复制")));
            cx.notify();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn port_locksmith_recognizes_only_explicit_prefix() {
        assert_eq!(filter("PORT: 8080"), Some("8080"));
        assert_eq!(filter("port:"), Some(""));
        assert_eq!(filter("Port: java"), Some("java"));
        assert_eq!(filter("测试:123"), None);
        assert_eq!(filter("https://localhost:8080"), None);
    }
    #[test]
    fn port_locksmith_finds_own_loopback_listener() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(query(&port.to_string()).iter().any(|h| {
            h.path
                .starts_with(&format!("{PREFIX}{}/{port}/TCP/", std::process::id()))
        }));
    }
}
