//! Google Drive 单条增量同步。只对比轻量元数据，确认变化后才读取附件。
//! 云端身份与版本由宿主维护。绝不将外部路径或组 ID 用作本机文件名和分组。
use super::*;
use crate::model::JsonValue;
use std::collections::VecDeque;
use std::fmt::Write;
use std::io::Read;

#[cfg(test)]
#[path = "drive_tests.rs"]
mod tests;

impl StoreInner {
    pub(super) fn remember_deletes(&mut self, ids: Option<&[u64]>, keep_pinned: bool) {
        let Some(queue) = &mut self.drive_deletes else {
            return;
        };
        let filter = ids.map(|ids| ids.iter().copied().collect::<HashSet<_>>());
        for entry in &self.entries {
            if entry.is_trashed()
                || self.hidden_ids.contains(&entry.id)
                || entry.kind == ClipKind::Files
                || (keep_pinned && entry.pinned)
                || filter.as_ref().is_some_and(|ids| !ids.contains(&entry.id))
            {
                continue;
            }
            if queue.len() == 5000 {
                queue.pop_front();
            }
            queue.push_back((entry.kind, entry.content_hash.clone()));
        }
    }
}

const MAX_IMAGE: usize = 16 * 1024 * 1024;

impl ClipboardStore {
    // 首次调用开始监听；过期清理、密码转入、云端删除都不经过此队列。
    pub(crate) fn drive_deleted(&self) -> Option<String> {
        let mut inner = self.inner.lock().ok()?;
        let mut result = String::from("[");
        for (kind, hash) in inner
            .drive_deletes
            .get_or_insert_with(VecDeque::new)
            .drain(..)
        {
            if result.len() > 1 {
                result.push(',');
            }
            write!(result, r#"{{"kind":"{}","contentHash":"#, kind.as_str()).ok()?;
            push_json_str(&hash, &mut result);
            result.push('}');
        }
        result.push(']');
        Some(result)
    }

    pub(crate) fn drive_index(&self) -> Option<String> {
        let inner = self.inner.lock().ok()?;
        let mut result = String::from("[");
        for e in inner
            .visible_entries()
            .filter(|e| e.kind != ClipKind::Files)
        {
            if result.len() > 1 {
                result.push(',');
            }
            write!(
                result,
                r#"{{"id":{},"kind":"{}","updatedAt":{},"pinned":{},"contentHash":"#,
                e.id,
                e.kind.as_str(),
                e.updated_ms,
                e.pinned
            )
            .ok()?;
            push_json_str(&e.content_hash, &mut result);
            result.push_str(r#","sourceApp":"#);
            push_json_str(&e.source_app, &mut result);
            result.push_str(r#","noteHash":"#);
            push_json_str(&fnv1a_128_hex(e.note.as_bytes()), &mut result);
            result.push('}');
        }
        result.push(']');
        Some(result)
    }

    pub(crate) fn drive_export(&self, id: u64) -> Option<String> {
        let (mut entry, blobs) = {
            let inner = self.inner.lock().ok()?;
            let entry = inner.visible_entries().find(|e| e.id == id)?;
            if entry.kind == ClipKind::Files || inner.matches_password(&entry.text) {
                return None;
            }
            let mut clean = entry.clone();
            if !clean.note.is_empty() && inner.matches_password(&clean.note) {
                clean.note.clear();
            }
            (clean, blobs_dir(&inner.data_dir))
        };
        entry.group_id.clear();
        entry.source_app.clear();
        let (mut ext, mut image, mut html, mut rtf) = (None, None, None, None);
        if entry.kind == ClipKind::Image {
            let name = sanitize_blob_filename(&entry.image_rel_path);
            if name.is_empty() {
                return None;
            }
            let mut bytes = Vec::new();
            fs::File::open(blobs.join(&name))
                .ok()?
                .take(MAX_IMAGE as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.is_empty() || bytes.len() > MAX_IMAGE {
                return None;
            }
            ext = Some(extract_safe_image_ext_from_filename(&entry.image_rel_path));
            image = Some(base64_encode(&bytes));
        } else if entry.kind == ClipKind::Text {
            html = read_optional_text_blob_base64(&blobs, &entry.html_rel_path);
            rtf = read_optional_text_blob_base64(&blobs, &entry.rtf_rel_path);
        }
        let mut result = String::new();
        append_backup_entry_json(
            &mut result,
            &entry,
            ext,
            image.as_deref(),
            html.as_deref(),
            rtf.as_deref(),
        );
        result.pop();
        result.push_str(r#","note":"#);
        push_json_str(&entry.note, &mut result);
        result.push('}');
        Some(result)
    }

    pub(crate) fn drive_apply(
        &self,
        payload: &str,
        device: &str,
        deleted: bool,
        sync_pin: bool,
    ) -> Result<u64, String> {
        if payload.len() > 24 * 1024 * 1024 {
            return Err("drive_payload_too_large".into());
        }
        let mut item = parse_json(payload)?;
        let kind = item
            .get("kind")
            .and_then(JsonValue::as_str)
            .and_then(ClipKind::from_str_loose)
            .filter(|k| *k != ClipKind::Files)
            .ok_or("invalid_drive_kind")?;
        let hash = item
            .get("contentHash")
            .and_then(JsonValue::as_str)
            .filter(|h| h.len() == 32 && h.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("invalid_drive_hash")?
            .to_owned();
        let mut inner = self.inner.lock().map_err(|_| "store_locked")?;
        let find = |store: &StoreInner| {
            store
                .visible_entries()
                .find(|e| e.kind == kind && e.content_hash == hash)
                .map(|e| e.id)
        };
        if deleted {
            let Some(id) = find(&inner) else { return Ok(0) };
            return Ok(if inner.soft_or_hard_delete_item(id).0 {
                id
            } else {
                0
            });
        }
        let text = item.get("text").and_then(JsonValue::as_str).unwrap_or("");
        if text.len() > MAX_TEXT_BYTES
            || text.contains('\0')
            || (kind != ClipKind::Image && compute_text_content_hash(kind, text) != hash)
        {
            return Err("invalid_drive_text".into());
        }
        if inner.matches_password(text) {
            return Ok(0);
        }
        let note = crate::model::normalize_note(
            item.get("note").and_then(JsonValue::as_str).unwrap_or(""),
        );
        let note = if !note.is_empty() && inner.matches_password(&note) {
            String::new()
        } else {
            note
        };
        let pinned = sync_pin
            && item
                .get("pinned")
                .and_then(JsonValue::as_bool)
                .unwrap_or(false);
        let source = format!(
            "☁ {}",
            device
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
                .take(64)
                .collect::<String>()
        );
        let JsonValue::Object(fields) = &mut item else {
            return Err("invalid_drive_item".into());
        };
        fields.retain(|(name, _)| {
            matches!(
                name.as_str(),
                "kind"
                    | "contentHash"
                    | "text"
                    | "htmlBase64"
                    | "rtfBase64"
                    | "imageBase64"
                    | "imageWidth"
                    | "imageHeight"
                    | "imageExt"
                    | "createdAt"
                    | "updatedAt"
                    | "copyCount"
            )
        });
        fields.push(("note".into(), JsonValue::String(note)));
        fields.push(("sourceApp".into(), JsonValue::String(source)));
        fields.push(("pinned".into(), JsonValue::Bool(pinned)));
        let root = JsonValue::Object(vec![("entries".into(), JsonValue::Array(vec![item]))]);
        inner.import_filtered_root(&root, true, true, true, false, Some(sync_pin))?;
        find(&inner).ok_or_else(|| "drive_import_failed".into())
    }
}

// 备份的置顶只增不减；实时同步按宿主已裁决的版本允许取消置顶和清空备注。
pub(super) fn merge_metadata(
    current: &mut ClipboardEntry,
    item: &JsonValue,
    pinned: bool,
    sync_pin: Option<bool>,
    source: &str,
    updated: u64,
) -> bool {
    let pin = if sync_pin == Some(true) {
        pinned
    } else {
        current.pinned || pinned
    };
    let mut changed = pin != current.pinned;
    current.pinned = pin;
    if sync_pin.is_some() {
        let note = item.get("note").and_then(JsonValue::as_str).unwrap_or("");
        if note != current.note {
            current.note = note.to_owned();
            changed = true;
        }
        if updated > current.updated_ms && current.source_app != source {
            current.source_app = source.to_owned();
            changed = true;
        }
        if changed {
            current.rebuild_derived_fields();
        }
    }
    changed
}
