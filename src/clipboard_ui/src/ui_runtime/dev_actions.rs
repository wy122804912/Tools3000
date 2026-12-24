// ─────────────────────────────────────────────────────────────────────────────
// ui_runtime/dev_actions.rs — 剪贴板开发者模式交互（脱敏粘贴/复制、结构化预览、JSONPath、双条 Diff）
// ─────────────────────────────────────────────────────────────────────────────

use super::*;
use crate::dev_preview;
use crate::ui_runtime::generated::DevKvItemView;

pub(super) fn sync_dev_preview_for_text(
    win: &ClipboardPopupWindow,
    kind: &str,
    full_text: &str,
    locale: &crate::i18n::LocaleBundle,
) {
    if kind != "text" {
        clear_dev_preview(win);
        return;
    }
    let Some(preview) = dev_preview::analyze(full_text) else {
        clear_dev_preview(win);
        return;
    };
    let fmt_badge = if preview.format == dev_preview::DetectedFormat::Jwt {
        locale.tr("devJwtUnverified")
    } else {
        preview.format.badge_label().to_string()
    };
    let is_json = preview.format.is_json();
    let paths: Vec<DevKvItemView> = preview
        .json_paths
        .iter()
        .map(|e| DevKvItemView {
            key: SharedString::from(e.path.as_str()),
            value: SharedString::from(e.value_preview.as_str()),
        })
        .collect();
    let params: Vec<DevKvItemView> = preview
        .url_params
        .iter()
        .map(|p| DevKvItemView {
            key: SharedString::from(p.key.as_str()),
            value: SharedString::from(p.value.as_str()),
        })
        .collect();
    let formatted_text = preview.formatted_text.clone();
    let minified = preview.minified_json.unwrap_or_default();

    let prev_mode = win.get_detail_dev_view_mode();
    let has_kv = !paths.is_empty() || !params.is_empty();
    let next_mode = match prev_mode {
        1 => 1,
        2 if has_kv => 2,
        _ => 0,
    };

    win.set_detail_dev_format_badge(SharedString::from(fmt_badge));
    win.set_detail_dev_is_json(is_json);
    win.set_detail_dev_has_structured(true);
    win.set_detail_dev_formatted_text(SharedString::from(formatted_text));
    win.set_detail_dev_minified_text(SharedString::from(minified));
    win.set_detail_dev_json_paths(ModelRc::new(VecModel::from(paths)));
    win.set_detail_dev_url_params(ModelRc::new(VecModel::from(params)));
    win.set_detail_dev_view_mode(next_mode);
}

pub(super) fn clear_dev_preview(win: &ClipboardPopupWindow) {
    win.set_detail_dev_has_structured(false);
    win.set_detail_dev_format_badge(SharedString::default());
    win.set_detail_dev_is_json(false);
    win.set_detail_dev_formatted_text(SharedString::default());
    win.set_detail_dev_minified_text(SharedString::default());
    win.set_detail_dev_json_paths(ModelRc::new(VecModel::from(Vec::<DevKvItemView>::new())));
    win.set_detail_dev_url_params(ModelRc::new(VecModel::from(Vec::<DevKvItemView>::new())));
    win.set_detail_dev_view_mode(0);
}

pub(super) fn compute_batch_can_diff(selected_ids: &[u64], items: &[ClipboardItemDto]) -> bool {
    if selected_ids.len() != 2 || selected_ids[0] == 0 || selected_ids[1] == 0 || selected_ids[0] == selected_ids[1] {
        return false;
    }
    let mut found = 0usize;
    for &id in selected_ids {
        if let Some(item) = items.iter().find(|i| i.id == id) {
            if item.kind == "text" || item.kind == "color" {
                found += 1;
            } else {
                return false;
            }
        }
    }
    found == 2
}

pub(super) fn trigger_diff_selected() {
    let pair = with_state(|st| {
        let inner = st.list_model.inner.borrow();
        let ids = &inner.selection.selected_ids;
        if !compute_batch_can_diff(ids, &inner.items) {
            return None;
        }
        Some((ids[0], ids[1]))
    })
    .flatten();
    let Some((left_id, right_id)) = pair else {
        return;
    };
    emit_host_action(json!({
        "action": "diffItems",
        "leftId": left_id,
        "rightId": right_id
    }));
}

pub(super) fn redact_item_index(idx: usize, auto_paste: bool) {
    let payload = with_state(|st| {
        let inner = st.list_model.inner.borrow();
        if inner.trash_mode {
            return None;
        }
        let item = inner.items.get(idx)?;
        if item.kind != "text" && item.kind != "color" {
            return None;
        }
        let hide_after = auto_paste && st.settings.hide_on_paste && !st.window_state.pinned;
        Some((
            json!({
                "action": "pasteRedactedItem",
                "id": item.id,
                "autoPaste": auto_paste,
                "hideAfter": hide_after
            }),
            hide_after,
            st.locale.clone(),
        ))
    })
    .flatten();
    let Some((mut msg, hide_after, locale)) = payload else {
        return;
    };
    if auto_paste {
        if let Some(win) = clone_window() {
            let was_focused = win.get_window_focused();
            attach_was_focused_flag(&mut msg, was_focused);
        }
    }
    emit_host_action(msg);
    if !hide_after {
        let toast_key = if auto_paste {
            "redactedPastedToast"
        } else {
            "redactedCopiedToast"
        };
        if let Some(w) = clone_window() {
            show_transient_toast(&w, locale.tr(toast_key));
        }
    }
}

pub(super) fn register_dev_callbacks(win: &ClipboardPopupWindow) {
    win.on_detail_redact_paste(|auto_paste| {
        run_ui_callback_guarded(|| {
            if let Some(idx) = with_state(|st| st.list_model.inner.borrow().selection.active_index) {
                redact_item_index(idx, auto_paste);
            }
        });
    });

    win.on_batch_diff(|| {
        run_ui_callback_guarded(trigger_diff_selected);
    });

    win.on_detail_dev_set_view_mode(|mode| {
        run_ui_callback_guarded(|| {
            if let Some(w) = clone_window() {
                w.set_detail_dev_view_mode(mode);
            }
        });
    });

    win.on_detail_dev_copy_text(|text| {
        run_ui_callback_guarded(|| {
            let s = text.to_string();
            if s.is_empty() {
                return;
            }
            emit_host_action(json!({ "action": "copyRawText", "text": s }));
            if let (Some(w), Some(locale)) = (clone_window(), with_state(|st| st.locale.clone())) {
                show_transient_toast(&w, locale.tr("copiedToast"));
            }
        });
    });

    win.on_detail_dev_minify(|| {
        run_ui_callback_guarded(|| {
            let Some(w) = clone_window() else { return };
            let min = w.get_detail_dev_minified_text().to_string();
            if min.is_empty() {
                return;
            }
            emit_host_action(json!({ "action": "copyRawText", "text": min }));
            if let Some(locale) = with_state(|st| st.locale.clone()) {
                show_transient_toast(&w, locale.tr("devMinifiedCopiedToast"));
            }
        });
    });

    win.on_detail_dev_transform(|op| {
        run_ui_callback_guarded(|| {
            let Some(w) = clone_window() else { return };
            if op.as_str() == "imageBase64" {
                let queued = with_state(|st| {
                    let inner = st.list_model.inner.borrow();
                    if inner.trash_mode { return None; }
                    let item = inner.items.get(inner.selection.active_index)?;
                    if item.kind != "image" { return None; }
                    let media = inner.media.as_ref()?.lock().ok()?;
                    Some(media.request_base64(&item.image_file))
                }).flatten();
                if queued != Some(true) {
                    if let Some(locale) = with_state(|st| st.locale.clone()) {
                        show_transient_toast(&w, locale.tr("imageBase64Error"));
                    }
                }
                return;
            }
            let src = w.get_detail_text().to_string();
            if src.is_empty() {
                return;
            }
            let transformed = match op.as_str() {
                "urlEncode" | "urlDecode" => {
                    let Some(value) = dev_preview::url_transform(src.trim(), op.as_str() == "urlDecode") else {
                        if let Some(locale) = with_state(|st| st.locale.clone()) {
                            show_transient_toast(&w, locale.tr("urlInvalid"));
                        }
                        return;
                    };
                    value
                }
                "escape" => dev_preview::escape_text(&src),
                "unescape" => dev_preview::unescape_text(&src),
                "minify" => dev_preview::minify_json_text(&src).unwrap_or(src),
                _ => return,
            };
            emit_host_action(json!({ "action": "copyRawText", "text": transformed }));
            if let Some(locale) = with_state(|st| st.locale.clone()) {
                show_transient_toast(&w, locale.tr("copiedToast"));
            }
        });
    });
}
