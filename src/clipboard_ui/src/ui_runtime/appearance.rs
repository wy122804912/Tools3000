//! 剪贴板弹窗的主题、语言和字体状态应用。
use super::*;

pub(super) fn apply_i18n_and_theme_to_window(win: &ClipboardPopupWindow) {
    let caps = tools3000_win32_shell::runtime_capabilities();
    win32_host::sync_last_caps_revision(caps.revision);
    let (
        dark,
        accent_col,
        font_family,
        is_rtl,
        effective_ui_scale,
        locale,
        total_count,
        settings,
        queue,
        sel_cnt,
    ) = match with_state(|st| {
        let accent_col =
            resolve_clipboard_accent_color(&st.accent_color, st.dark, caps.high_contrast);
        let effective_ui_scale =
            resolve_clipboard_effective_ui_scale(st.ui_scale, caps.text_scale_factor);
        st.list_model.inner.borrow_mut().ui_scale = effective_ui_scale;
        let bundled_noto = if font_loader::is_system_font_preferred(&st.font_family_pref) {
            None
        } else {
            font_loader::cached_noto_sc_family()
        };
        let font_family = st
            .locale
            .lang
            .primary_font_family(bundled_noto)
            .to_string();
        (
            st.dark,
            accent_col,
            font_family,
            st.locale.is_rtl,
            effective_ui_scale,
            st.locale.clone(),
            st.total_count,
            st.settings.clone(),
            st.queue_state.clone(),
            st.list_model.inner.borrow().selection.selected_ids.len(),
        )
    }) {
        Some(v) => v,
        None => return,
    };

    let tokens = win.global::<ThemeTokens>();
    tokens.invoke_sync_palette(dark);
    tokens.set_high_contrast(caps.high_contrast);
    tokens.set_reduced_motion(caps.reduced_motion);
    tokens.set_accent(accent_col);
    tokens.set_font_family(SharedString::from(font_family));
    tokens.set_is_rtl(is_rtl);
    tokens.set_ui_scale(effective_ui_scale);

    let tr = win.global::<I18nStrings>();
    tr.set_popup_title(SharedString::from(locale.tr("popupTitle")));
    tr.set_search_placeholder(SharedString::from(locale.tr("searchPlaceholder")));
    tr.set_filter_all(SharedString::from(locale.tr("filterAll")));
    tr.set_filter_pinned(SharedString::from(locale.tr("filterPinned")));
    tr.set_filter_password(SharedString::from(locale.tr("filterPassword")));
    tr.set_protect_text(SharedString::from(locale.tr("protectText")));
    tr.set_filter_text(SharedString::from(locale.tr("filterText")));
    tr.set_filter_image(SharedString::from(locale.tr("filterImage")));
    tr.set_filter_files(SharedString::from(locale.tr("filterFiles")));
    tr.set_filter_color(SharedString::from(locale.tr("filterColor")));
    tr.set_hide_pinned_btn(SharedString::from(locale.tr("hidePinnedBtn")));
    tr.set_show_pinned_btn(SharedString::from(locale.tr("showPinnedBtn")));
    tr.set_queue_btn(SharedString::from(locale.tr("queueBtn")));
    tr.set_multi_select_btn(SharedString::from(locale.tr("multiSelectBtn")));
    tr.set_total_count_text(SharedString::from(
        locale.tr_fmt("totalCountBadge", &[("count", &total_count.to_string())]),
    ));
    tr.set_group_all(SharedString::from(locale.tr("groupAll")));
    tr.set_group_none(SharedString::from(locale.tr("groupNone")));
    tr.set_new_group_btn(SharedString::from(locale.tr("newGroupBtn")));
    tr.set_new_group_placeholder(SharedString::from(locale.tr("newGroupPlaceholder")));
    tr.set_loading(SharedString::from(locale.tr("loading")));
    tr.set_empty_hint(SharedString::from(locale.tr("emptyHint")));
    tr.set_select_item_hint(SharedString::from(locale.tr("selectItemHint")));
    tr.set_rich_text_badge(SharedString::from(locale.tr("richTextBadge")));
    tr.set_rich_text_preserved(SharedString::from(locale.tr("richTextPreserved")));
    tr.set_action_paste(SharedString::from(locale.tr("actionPaste")));
    tr.set_action_paste_plain(SharedString::from(locale.tr("actionPastePlain")));
    tr.set_action_copy_only(SharedString::from(locale.tr("actionCopyOnly")));
    tr.set_action_add_to_queue(SharedString::from(locale.tr("actionAddToQueue")));
    tr.set_action_edit(SharedString::from(locale.tr("actionEdit")));
    tr.set_action_save_edit(SharedString::from(locale.tr("actionSaveEdit")));
    tr.set_action_cancel_edit(SharedString::from(locale.tr("actionCancelEdit")));
    tr.set_action_pin_image(SharedString::from(locale.tr("actionPinImage")));
    tr.set_action_pin_to_screen(SharedString::from(locale.tr("actionPinToScreen")));
    tr.set_action_send_to_phone(SharedString::from(locale.tr("actionSendToPhone")));
    let reannotate_label = SharedString::from(locale.tr("reannotateImageBtn"));
    tr.set_action_reannotate(reannotate_label.clone());
    tr.set_action_ocr_image(SharedString::from(locale.tr("actionOcrImage")));
    tr.set_action_translate_image(SharedString::from(locale.tr("actionTranslateImage")));
    tr.set_action_pin(SharedString::from(locale.tr("actionPin")));
    tr.set_action_unpin(SharedString::from(locale.tr("actionUnpin")));
    tr.set_action_delete(SharedString::from(locale.tr("actionDelete")));
    tr.set_open_folder_btn(SharedString::from(locale.tr("openFolderBtn")));
    tr.set_copy_paths_btn(SharedString::from(locale.tr("copyPathsBtn")));
    tr.set_file_missing_tag(SharedString::from(locale.tr("fileMissingTag")));
    tr.set_open_viewer_btn(SharedString::from(locale.tr("openViewerBtn")));
    tr.set_save_image_as_btn(SharedString::from(locale.tr("saveImageAsBtn")));
    tr.set_queue_paste_next_btn(SharedString::from(locale.tr("queuePasteNextBtn")));
    tr.set_queue_autofill_btn(SharedString::from(locale.tr("queueAutoFillBtn")));
    tr.set_queue_stop_autofill_btn(SharedString::from(locale.tr("queueStopAutoFillBtn")));
    tr.set_queue_step_back_btn(SharedString::from(locale.tr("queueStepBackBtn")));
    tr.set_queue_skip_btn(SharedString::from(locale.tr("queueSkipBtn")));
    tr.set_queue_loop_btn(SharedString::from(locale.tr("queueLoopBtn")));
    tr.set_queue_clear_btn(SharedString::from(locale.tr("queueClearBtn")));
    tr.set_select_all(SharedString::from(locale.tr("selectAll")));
    tr.set_clear_selection(SharedString::from(locale.tr("clearSelection")));
    tr.set_batch_paste_queue(SharedString::from(locale.tr("batchPasteQueue")));
    tr.set_batch_merge_paste(SharedString::from(locale.tr("batchMergePaste")));
    tr.set_batch_move_to_group(SharedString::from(locale.tr("batchMoveToGroup")));
    tr.set_sep_newline(SharedString::from(locale.tr("sepNewline")));
    tr.set_sep_blank_line(SharedString::from(locale.tr("sepBlankLine")));
    tr.set_sep_space(SharedString::from(locale.tr("sepSpace")));
    tr.set_hint_quick_paste(SharedString::from(locale.tr("hintQuickPaste")));
    tr.set_hint_paste(SharedString::from(locale.tr("hintPaste")));
    tr.set_hint_plain_text(SharedString::from(locale.tr("hintPlainText")));
    tr.set_hint_multi_select(SharedString::from(locale.tr("hintMultiSelect")));
    tr.set_hint_drag_key(SharedString::from(locale.tr("hintDragKey")));
    tr.set_hint_drag_paste(SharedString::from(locale.tr("hintDragPaste")));
    tr.set_hint_close(SharedString::from(locale.tr("hintClose")));
    tr.set_persisted_badge(SharedString::from(locale.tr("persistedBadge")));
    tr.set_context_move_to_group(SharedString::from(locale.tr("contextMoveToGroup")));
    tr.set_drag_to_group_tip(SharedString::from(locale.tr("dragToGroupTip")));
    tr.set_tip_fix_placement(SharedString::from(locale.tr("fixPlacement")));
    tr.set_tip_unfix_placement(SharedString::from(locale.tr("unfixPlacement")));
    tr.set_tip_pin_window(SharedString::from(locale.tr("pinWindow")));
    tr.set_tip_unpin_window(SharedString::from(locale.tr("unpinWindow")));
    tr.set_tip_maximize_window(SharedString::from(locale.tr("maximizeWindow")));
    tr.set_tip_restore_window(SharedString::from(locale.tr("restoreWindow")));
    tr.set_tip_close_window(SharedString::from(locale.tr("closeWindow")));
    tr.set_tip_clear_search(SharedString::from(locale.tr("clearSearch")));
    tr.set_tip_hide_pinned(SharedString::from(locale.tr("hidePinnedTip")));
    tr.set_tip_show_pinned(SharedString::from(locale.tr("showPinnedTip")));
    tr.set_tip_multi_select(SharedString::from(locale.tr("multiSelectTip")));
    tr.set_tip_clear_history(SharedString::from(locale.tr("clearHistoryBtn")));
    tr.set_clear_history_short(SharedString::from(locale.tr("clearHistoryShort")));
    tr.set_confirm_clear_history_btn(SharedString::from(locale.tr("confirmClearHistoryBtn")));
    tr.set_density_comfortable(SharedString::from(locale.tr("densityComfortable")));
    tr.set_density_standard(SharedString::from(locale.tr("densityStandard")));
    tr.set_density_compact(SharedString::from(locale.tr("densityCompact")));
    tr.set_tooltip_list_density(SharedString::from(locale.tr("tooltipListDensity")));
    tr.set_density_scope_hint_text(SharedString::from(locale.tr("densityScopeHintText")));
    tr.set_density_scope_hint_enable_btn(SharedString::from(locale.tr("densityScopeHintEnableBtn")));
    tr.set_density_scope_hint_keep_btn(SharedString::from(locale.tr("densityScopeHintKeepBtn")));
    tr.set_tip_show_preview_pane(SharedString::from(locale.tr("tipShowPreviewPane")));
    tr.set_tip_hide_preview_pane(SharedString::from(locale.tr("tipHidePreviewPane")));
    tr.set_tip_enable_minimal_mode(SharedString::from(locale.tr("tipEnableMinimalMode")));
    tr.set_tip_disable_minimal_mode(SharedString::from(locale.tr("tipDisableMinimalMode")));
    tr.set_action_edit_note(SharedString::from(locale.tr("actionEditNote")));
    tr.set_add_note_hint(SharedString::from(locale.tr("addNoteHint")));
    tr.set_note_placeholder(SharedString::from(locale.tr("notePlaceholder")));
    tr.set_action_redact_paste(SharedString::from(locale.tr("actionRedactPaste")));
    tr.set_action_redact_copy(SharedString::from(locale.tr("actionRedactCopy")));
    tr.set_batch_diff_btn(SharedString::from(locale.tr("batchDiffBtn")));
    tr.set_dev_view_raw(SharedString::from(locale.tr("devViewRaw")));
    tr.set_dev_view_pretty(SharedString::from(locale.tr("devViewPretty")));
    tr.set_dev_view_paths(SharedString::from(locale.tr("devViewPaths")));
    tr.set_url_encode(SharedString::from(locale.tr("urlEncode")));
    tr.set_url_decode(SharedString::from(locale.tr("urlDecode")));
    tr.set_copy_base64(SharedString::from(locale.tr("copyBase64")));
    tr.set_dev_view_params(SharedString::from(locale.tr("devViewParams")));
    tr.set_dev_minify_btn(SharedString::from(locale.tr("devMinifyBtn")));
    tr.set_dev_escape_btn(SharedString::from(locale.tr("devEscapeBtn")));
    tr.set_dev_unescape_btn(SharedString::from(locale.tr("devUnescapeBtn")));
    tr.set_dev_copy_view_btn(SharedString::from(locale.tr("devCopyViewBtn")));

    let pin_img_label = if settings.pin_paste_hotkey.trim().is_empty() {
        locale.tr("actionPinImage")
    } else {
        locale.tr_fmt(
            "actionPinImageWithShortcut",
            &[("shortcut", settings.pin_paste_hotkey.trim())],
        )
    };
    win.set_detail_pin_image_label(SharedString::from(pin_img_label));
    win.set_detail_reannotate_image_label(reannotate_label);
    win.set_detail_editable_layers_badge(SharedString::from(locale.tr("editableLayersBadge")));

    sync_queue_bar_to_window(win, &locale, &settings, &queue);
    sync_selection_bar_to_window(win, &locale, sel_cnt);
    crate::trash_ops::sync_trash_i18n_and_chrome(win);
    crate::pin_order::sync_pin_order_i18n(win);
}
