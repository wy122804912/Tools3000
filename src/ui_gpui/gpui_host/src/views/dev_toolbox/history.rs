//! The settings store and its cloud backup never need toolbox contents.
//! The optional Drive sync worker accesses the same history under a file lock.
use std::{
    collections::{hash_map::DefaultHasher, HashSet},
    fs::{self, File, OpenOptions},
    hash::Hasher,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::engine::{self, Options, Output, Request, Tool, MAX_INPUT_BYTES};

mod curl;
#[cfg(test)]
mod tests;

static LOCK: Mutex<()> = Mutex::new(());
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
const INDEX: &str = "index.json";
const IO_ERROR: &str = "Cannot access local toolbox history";
const INVALID_INDEX: &str = "Invalid toolbox history index";
const MISSING: &str = "History entry is unavailable";
const INVALID_BODY: &str = "Invalid history data";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Json,
    Codec,
    Curl,
}

impl From<Tool> for Category {
    fn from(tool: Tool) -> Self {
        match tool {
            Tool::Json => Self::Json,
            Tool::Curl => Self::Curl,
            _ => Self::Codec,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    pub enabled: bool,
    pub max_days: u32,
    pub max_items: usize,
    pub max_mib: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            enabled: true,
            max_days: 90,
            max_items: 500,
            max_mib: 100,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub timestamp_ms: i64,
    pub options: Options,
    pub summary: String,
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub remark: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub delimiter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at_ms: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(flatten)]
    record: Record,
    // Multiple operations on the same bytes can share one immutable file.
    body: String,
    // Narrow down duplicate candidates before comparing the original bytes.
    fingerprint: u64,
    // Sync metadata changes without changing the displayed execution time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sync_modified_ms: Option<i64>,
    // Replaying a local timestamp after moving time zones must not change it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_uri_header: Option<String>,
}

fn id() -> String {
    format!(
        "{:016x}{:08x}{:016x}",
        Utc::now().timestamp_micros(),
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn valid_id(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn directory(root: &Path, category: Category) -> Result<PathBuf, String> {
    if root.as_os_str().is_empty() {
        return Err(IO_ERROR.into());
    }
    let name = match category {
        Category::Json => "json",
        Category::Codec => "codec",
        Category::Curl => "curl",
    };
    Ok(root.join("dev_toolbox").join("history").join(name))
}

// File::lock on Windows uses LockFileEx. Keep the file outside the category
// so the orphan collector and clear operations can never unlink an active lock.
fn lock_history(dir: &Path) -> Result<File, String> {
    let parent = dir.parent().ok_or(IO_ERROR)?;
    fs::create_dir_all(parent).map_err(|_| IO_ERROR)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.with_extension("lock"))
        .map_err(|_| IO_ERROR)?;
    file.lock().map_err(|_| IO_ERROR)?;
    Ok(file)
}

pub(super) fn revision(root: &Path, category: Category) -> Option<std::time::SystemTime> {
    fs::metadata(directory(root, category).ok()?.join(INDEX))
        .ok()?
        .modified()
        .ok()
}

// Only explicit delete/clear creates a deletion marker. Expiring an entry or
// dropping it for a local size limit must not erase it on another machine.
// These local ids are never reused (including when importing across devices).
fn remember_deleted<'a>(
    dir: &Path,
    deleted: impl Iterator<Item = &'a String>,
) -> Result<(), String> {
    let path = dir.with_extension("deleted");
    let mut ids: Vec<String> = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return Err(IO_ERROR.into()),
    };
    ids.retain(|id| valid_id(id));
    ids.extend(deleted.cloned());
    ids.drain(..ids.len().saturating_sub(10_000));
    atomic_write(dir, &path, &serde_json::to_vec(&ids).map_err(|_| IO_ERROR)?)
}

fn body_path(dir: &Path, body: &str) -> PathBuf {
    dir.join(format!("{body}.bin"))
}

fn max_body_size(category: Category) -> usize {
    match category {
        Category::Curl => curl::MAX_STORED,
        _ => MAX_INPUT_BYTES,
    }
}

fn read_index(dir: &Path, category: Category) -> Result<Vec<Entry>, String> {
    let data = match fs::read(dir.join(INDEX)) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(IO_ERROR.into()),
    };
    let entries: Vec<Entry> = serde_json::from_slice(&data).map_err(|_| INVALID_INDEX)?;
    if entries.iter().any(|e| {
        !valid_id(&e.record.id)
            || !valid_id(&e.body)
            || e.record.size_bytes > max_body_size(category) as u64
            || e.record.options.tool == Tool::Password
            || Category::from(e.record.options.tool) != category
    }) {
        return Err(INVALID_INDEX.into());
    }
    Ok(entries)
}

fn atomic_write(dir: &Path, dest: &Path, data: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|_| IO_ERROR)?;
    let tmp = dir.join(format!("{}.tmp", id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| IO_ERROR)?;
    let written = file.write_all(data).and_then(|_| file.sync_all());
    drop(file);
    if written.and_then(|_| fs::rename(&tmp, dest)).is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(IO_ERROR.into());
    }
    Ok(())
}

// Commit the index only after the new body has been flushed. Old bodies are
// removed after the commit, so an interrupted write never corrupts the old list.
fn commit(dir: &Path, entries: &[Entry], removed: Vec<Entry>) -> Result<(), String> {
    let data = serde_json::to_vec(entries).map_err(|_| INVALID_INDEX)?;
    atomic_write(dir, &dir.join(INDEX), &data)?;
    let referenced: HashSet<_> = entries.iter().map(|e| &e.body).collect();
    for entry in removed {
        if !referenced.contains(&entry.body) {
            if let Err(err) = fs::remove_file(body_path(dir, &entry.body)) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(IO_ERROR.into());
                }
            }
        }
    }
    Ok(())
}

fn trim(entries: &mut Vec<Entry>, limits: Limits, now: i64) -> Vec<Entry> {
    let oldest = now.saturating_sub(i64::from(limits.max_days) * 86_400_000);
    let mut budget = limits.max_mib.saturating_mul(1024 * 1024);
    let mut counted = HashSet::new();
    let mut keep = 0;
    for e in entries.iter().take(limits.max_items) {
        if e.record.timestamp_ms < oldest {
            break;
        }
        if counted.insert(&e.body) {
            let Some(left) = budget.checked_sub(e.record.size_bytes) else {
                break;
            };
            budget = left;
        }
        keep += 1;
    }
    entries.split_off(keep)
}

fn load(dir: &Path, category: Category, limits: Limits) -> Result<Vec<Entry>, String> {
    let mut entries = read_index(dir, category)?;
    let removed = trim(&mut entries, limits, Utc::now().timestamp_millis());
    if !removed.is_empty() {
        commit(dir, &entries, removed)?;
    }
    Ok(entries)
}

fn read_body(dir: &Path, entry: &Entry) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    File::open(body_path(dir, &entry.body))
        .map_err(|_| MISSING)?
        .take(entry.record.size_bytes + 1)
        .read_to_end(&mut data)
        .map_err(|_| IO_ERROR)?;
    if data.len() as u64 != entry.record.size_bytes {
        return Err(INVALID_BODY.into());
    }
    Ok(data)
}

pub fn list(
    root: &Path,
    category: Category,
    limits: Limits,
    search: &str,
) -> Result<Vec<Record>, String> {
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    let entries = load(&dir, category, limits)?;
    let keyword = search.trim().to_lowercase();
    let mut matches = Vec::new();
    for entry in entries {
        if !keyword.is_empty()
            && !entry.record.remark.to_lowercase().contains(&keyword)
            && !entry.record.summary.to_lowercase().contains(&keyword)
            && !format!("{:?}", entry.record.options.tool)
                .to_lowercase()
                .contains(&keyword)
        {
            if entry.record.options.tool == Tool::Image || entry.record.options.image_input() {
                continue;
            }
            let Ok(data) = read_body(&dir, &entry) else {
                continue;
            };
            if !String::from_utf8_lossy(&data)
                .to_lowercase()
                .contains(&keyword)
            {
                continue;
            }
        }
        matches.push(entry.record);
    }
    // 仅展示时按置顶时间排序。索引仍按使用时间排列，清理规则不变。
    matches.sort_by_key(|r| std::cmp::Reverse(r.pinned_at_ms));
    Ok(matches)
}

pub fn prune(root: &Path, category: Category, limits: Limits) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    let entries = load(&dir, category, limits)?;
    remove_orphans(&dir, &entries)
}

// A crash between committing the body and the index may leave an unreferenced
// file. Only consider files named by this module in the category directory.
fn remove_orphans(dir: &Path, entries: &[Entry]) -> Result<(), String> {
    let files = match fs::read_dir(dir) {
        Ok(files) => files,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(IO_ERROR.into()),
    };
    let referenced: HashSet<_> = entries.iter().map(|e| e.body.as_str()).collect();
    for file in files {
        let file = file.map_err(|_| IO_ERROR)?;
        let name = file.file_name();
        let Some((stem, ext)) = name.to_str().and_then(|s| s.rsplit_once('.')) else {
            continue;
        };
        if valid_id(stem)
            && (ext == "tmp" || (ext == "bin" && !referenced.contains(stem)))
            && file.file_type().is_ok_and(|kind| kind.is_file())
        {
            fs::remove_file(file.path()).map_err(|_| IO_ERROR)?;
        }
    }
    Ok(())
}

fn summary(request: &Request, output: &Output) -> String {
    if request.options.tool == Tool::Curl {
        return output.http.as_ref().map(curl::summary).unwrap_or_default();
    }
    if request.options.tool == Tool::Image {
        return format!(
            "{} · {} × {}",
            output.format.to_ascii_uppercase(),
            output.width,
            output.height
        );
    }
    if request.options.tool == Tool::Token {
        // 索引不复制凭据或个人字段，原文仅存在对应的历史正文。
        return "JWT".into();
    }
    let text = if request.options.tool == Tool::Qr && !request.options.qr_generate {
        &output.output
    } else {
        &request.input
    };
    let mut s: String = text
        .trim_start()
        .chars()
        .take(80)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    if matches!(request.options.tool, Tool::Time | Tool::Calculator) {
        s.push_str(" → ");
        s.push_str(&output.output);
    }
    s
}

// Settings belonging to another tab must not create a duplicate.
fn same_operation(a: Options, b: Options) -> bool {
    a.tool == b.tool
        && match a.tool {
            Tool::Json => a.pretty == b.pretty && (!a.pretty || a.indent == b.indent),
            Tool::Text => a.from == b.from && a.to == b.to,
            Tool::Time => a.time_unit == b.time_unit && a.utc == b.utc,
            Tool::Image => a.image_encode == b.image_encode,
            Tool::Qr => a.qr_generate == b.qr_generate,
            Tool::Token | Tool::Calculator | Tool::Statistics | Tool::Curl => true,
            Tool::Delimiter | Tool::Sets => {
                a.split_by == b.split_by && a.join_with == b.join_with
                    && a.list.order == b.list.order && a.list.keep_spaces == b.list.keep_spaces
                    && if a.tool == Tool::Sets {
                        a.list.operation == b.list.operation
                    } else {
                        a.list.dedup == b.list.dedup
                    }
            },
            Tool::Password | Tool::Table | Tool::Diff | Tool::Cron | Tool::Regex | Tool::BackendConvert | Tool::Hosts | Tool::Env => false,
        }
}

pub fn save(
    root: &Path,
    request: &Request,
    output: &Output,
    limits: Limits,
) -> Result<Option<Record>, String> {
    if !limits.enabled || request.options.tool == Tool::Password {
        return Ok(None);
    }
    let options = request.options;
    let category = Category::from(options.tool);
    let snapshot;
    let bytes = match options.tool {
        Tool::Curl => {
            let response = output.http.as_ref().ok_or(INVALID_BODY)?;
            snapshot = curl::encode(&request.input, response)?;
            snapshot.as_slice()
        }
        Tool::Sets => {
            snapshot = engine::sets::pack_body(request);
            snapshot.as_slice()
        }
        Tool::Image => &output.image_bytes[..],
        Tool::Qr if !options.qr_generate => &request.bytes[..],
        _ => request.input.as_bytes(),
    };
    if bytes.len() > max_body_size(category)
        || bytes.len() as u64 > limits.max_mib.saturating_mul(1024 * 1024)
    {
        return Err("Entry exceeds history size limit".into());
    }
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    let mut entries = read_index(&dir, category)?;
    let mut hasher = DefaultHasher::new();
    hasher.write(if category == Category::Curl {
        request.input.as_bytes()
    } else {
        bytes
    });
    let fingerprint = hasher.finish();
    let previous_body = entries
        .iter()
        .filter(|e| e.fingerprint == fingerprint)
        .find(|e| {
            if category == Category::Curl {
                read_body(&dir, e)
                    .and_then(|data| curl::decode(&data))
                    .is_ok_and(|(command, _)| command == request.input)
            } else {
                e.record.size_bytes == bytes.len() as u64
                    && read_body(&dir, e).is_ok_and(|data| data == bytes)
            }
        })
        .map(|e| e.body.clone());
    let delimiter =
        if options.tool == Tool::Delimiter {
            request.delimiter.as_str()
        } else {
            ""
        };
    let existing = entries.iter().position(|e| {
        Some(&e.body) == previous_body.as_ref()
            && same_operation(e.record.options, options)
            && e.record.delimiter == delimiter
    });
    let previous = existing.map(|i| entries.remove(i));
    let (record_id, remark, pinned_at_ms) = if let Some(entry) = &previous {
        let r = &entry.record;
        (r.id.clone(), r.remark.clone(), r.pinned_at_ms)
    } else {
        (id(), String::new(), None)
    };
    // Identical requests can produce different responses. Publish a fresh
    // snapshot first and only retire the old one after the index is durable.
    let reuse = previous_body.filter(|_| category != Category::Curl);
    let new_body = reuse.is_none();
    let body = reuse.unwrap_or_else(id);
    let record = Record {
        id: record_id,
        delimiter: delimiter.to_owned(),
        remark,
        pinned_at_ms,
        timestamp_ms: Utc::now().timestamp_millis(),
        options,
        summary: summary(request, output),
        size_bytes: bytes.len() as u64,
    };
    let path = body_path(&dir, &body);
    entries.insert(
        0,
        Entry {
            record: record.clone(),
            body,
            fingerprint,
            sync_modified_ms: Some(previous.as_ref().map_or(record.timestamp_ms, |old| {
                record.timestamp_ms.max(
                    old.sync_modified_ms
                        .unwrap_or(old.record.timestamp_ms)
                        .saturating_add(1),
                )
            })),
            time_result: (options.tool == Tool::Time).then(|| output.output.clone()),
            data_uri_header: if options.tool == Tool::Image && !options.image_encode {
                request
                    .input
                    .trim_start()
                    .split_once(',')
                    .map(|(header, _)| header.to_owned())
            } else {
                None
            },
        },
    );
    let mut removed = trim(&mut entries, limits, record.timestamp_ms);
    removed.extend(previous);
    if entries.is_empty() {
        return Ok(None);
    }
    if new_body {
        atomic_write(&dir, &path, bytes)?;
    }
    commit(&dir, &entries, removed)?;
    Ok(Some(record))
}

pub fn restore(root: &Path, category: Category, id: &str) -> Result<(Request, Output), String> {
    let (entry, data) = {
        let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
        let dir = directory(root, category)?;
        let _file_lock = lock_history(&dir)?;
        let entry = read_index(&dir, category)?
            .into_iter()
            .find(|e| e.record.id == id)
            .ok_or(MISSING)?;
        let data = read_body(&dir, &entry)?;
        (entry, data)
    };
    let options = entry.record.options;
    let mut request = Request {
        delimiter: entry.record.delimiter,
        options,
        ..Default::default()
    };
    if options.tool == Tool::Curl {
        let (command, response) = curl::decode(&data)?;
        request.input = command;
        return Ok((request, engine::http_output(response, options)));
    }
    if options.tool == Tool::Image || options.image_input() {
        if options.image_input() {
            request.bytes = data;
        } else {
            if let Some(header) = entry.data_uri_header {
                request.input = header;
                request.input.push(',');
            }
            STANDARD.encode_string(data, &mut request.input);
        }
    } else {
        request.input = String::from_utf8(data).map_err(|_| INVALID_BODY)?;
    }
    if options.tool == Tool::Sets {
        engine::sets::restore_body(&mut request)?;
    }
    let output = if options.tool == Tool::Time {
        Output {
            output: entry.time_result.ok_or(INVALID_BODY)?,
            ..Default::default()
        }
    } else {
        engine::run(&request).map_err(|err| err.message)?
    };
    Ok((request, output))
}

pub enum Change {
    Pin(String, bool),
    Remark(String, String),
    Delete(String),
    Clear,
}

// 备注和置顶仅修改索引，不能更新执行时间或重写多个条目共享的正文。
pub fn change(root: &Path, category: Category, change: Change) -> Result<(), String> {
    match change {
        Change::Delete(id) => delete(root, category, &id),
        Change::Clear => clear(root, category),
        Change::Pin(id, pinned) => update_record(root, category, &id, |r| {
            r.pinned_at_ms = pinned.then(|| Utc::now().timestamp_millis());
        }),
        Change::Remark(id, text) => {
            let text = text.trim();
            if text.chars().count() > 256 {
                return Err("备注最多 256 个字符".into());
            }
            update_record(root, category, &id, |r| r.remark = text.to_owned())
        }
    }
}

fn update_record(
    root: &Path,
    category: Category,
    id: &str,
    update: impl FnOnce(&mut Record),
) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    let mut entries = read_index(&dir, category)?;
    let entry = entries
        .iter_mut()
        .find(|e| e.record.id == id)
        .ok_or(MISSING)?;
    update(&mut entry.record);
    entry.sync_modified_ms = Some(
        Utc::now().timestamp_millis().max(
            entry
                .sync_modified_ms
                .unwrap_or(entry.record.timestamp_ms)
                .saturating_add(1),
        ),
    );
    commit(&dir, &entries, Vec::new())
}

pub fn delete(root: &Path, category: Category, id: &str) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    let mut entries = read_index(&dir, category)?;
    let i = entries
        .iter()
        .position(|e| e.record.id == id)
        .ok_or(MISSING)?;
    let removed = entries.remove(i);
    commit(&dir, &entries, vec![removed])?;
    remember_deleted(&dir, std::iter::once(&id.to_owned()))
}

pub fn clear(root: &Path, category: Category) -> Result<(), String> {
    let _lock = LOCK.lock().map_err(|_| IO_ERROR)?;
    let dir = directory(root, category)?;
    let _file_lock = lock_history(&dir)?;
    // Explicit clearing must also work when a damaged index cannot be loaded.
    if dir.exists() {
        let removed = read_index(&dir, category).unwrap_or_default();
        atomic_write(&dir, &dir.join(INDEX), b"[]")?;
        remember_deleted(&dir, removed.iter().map(|e| &e.record.id))?;
        remove_orphans(&dir, &[])?;
    }
    Ok(())
}
