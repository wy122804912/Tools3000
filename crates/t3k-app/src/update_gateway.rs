//! Portable fork updates. Query only the personal GitHub repository.
//! A public redirect identifies a release, never an authenticated binary.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::compliance_guard::ComplianceGuard;
use crate::http_client::{self, DownloadCancelToken, HttpRequestOptions};
use crate::rpc_domains::resilient_downloader::{
    ResilientDownloadOptions, atomic_move_part_to_dest, download_to_part_file,
};
use crate::rpc_domains::update_ops::{
    build_update_download_mirrors, is_trusted_release_download_url,
};
use serde_json::{Value, json};
use t3k_config::ConfigStore;
use t3k_logging::{t3k_info, t3k_warn};
use t3k_system::fs_atomic::atomic_write_str;
use t3k_update::trust_policy::{
    AuthoritativeManifestState, HostAuthenticodeTier, ManifestFetchStatus, TargetAuthenticodeState,
    UpdateTrustPolicyInput, classify_manifest_http_fetch, evaluate_update_trust_policy,
    needs_manifest_or_signature_fetch,
};
use t3k_update::{
    CURRENT_APP_VERSION, UpdateCheckProvider, UpdateStateSnapshot, compute_file_sha256_hex,
    extract_expected_sha256_for_asset, is_newer_strict_release_semver,
    is_strict_prerelease_semver, normalize_strict_release_tag, personal,
};

pub(crate) struct HttpUpdateCheckProvider {
    config: Arc<ConfigStore>,
    compliance: Arc<ComplianceGuard>,
    data_dir: PathBuf,
    cache: Mutex<Option<(String, Value)>>,
}

impl HttpUpdateCheckProvider {
    pub(crate) fn new(
        config: Arc<ConfigStore>,
        compliance: Arc<ComplianceGuard>,
        data_dir: PathBuf,
    ) -> Self {
        Self {
            config,
            compliance,
            data_dir,
            cache: Mutex::default(),
        }
    }
}

fn valid_etag(raw: &str) -> bool {
    let opaque = raw.strip_prefix("W/").unwrap_or(raw);
    raw.len() <= 256
        && opaque.len() >= 2
        && opaque.starts_with('"')
        && opaque.ends_with('"')
        && opaque[1..opaque.len() - 1]
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"')
}

fn api_release(
    response: http_client::HttpExtendedResponse,
    cache: &mut Option<(String, Value)>,
) -> Option<Value> {
    if response.status_code == 304 {
        return cache.as_ref().map(|(_, doc)| doc.clone());
    }
    if response.status_code != 200 {
        return None;
    }
    let doc: Value = serde_json::from_slice(&response.body).ok()?;
    let tag = doc["tag_name"].as_str()?;
    if !personal::valid_tag(tag)
        || doc["draft"] != false
        || doc["prerelease"] != false
        || doc["html_url"] != format!("{}/tag/{tag}", personal::RELEASES)
        || !doc["assets"].is_array()
    {
        return None;
    }
    *cache = response
        .headers
        .get("etag")
        .filter(|v| valid_etag(v))
        .map(|v| (v.clone(), doc.clone()));
    Some(doc)
}
fn redirect_release_doc(location: &str) -> Option<Value> {
    let tag = personal::tag_from_location(location)?;
    let pkg = personal::package_name(tag);
    let assets = [pkg.as_str(), personal::SUMS, personal::SIGNATURE]
        .into_iter()
        .map(|name| {
            json!({
                "name": name,
                "browser_download_url": personal::asset_url(tag, name),
            })
        })
        .collect::<Vec<_>>();
    Some(json!({
        "tag_name": tag,
        "html_url": format!("{}/tag/{tag}", personal::RELEASES),
        "assets": assets,
    }))
}
fn latest(opts: &HttpRequestOptions, cache: &mut Option<(String, Value)>) -> Option<Value> {
    let mut headers = vec![("Accept", "application/vnd.github+json")];
    if let Some((etag, _)) = cache.as_ref() {
        headers.push(("If-None-Match", etag.as_str()))
    }
    if let Ok(reply) = http_client::http_request_extended(
        "GET",
        personal::API,
        &headers,
        None,
        opts,
        false,
        &["ETag"],
    ) && let Some(doc) = api_release(reply, cache)
    {
        return Some(doc);
    }
    let response =
        http_client::http_request_extended("GET", personal::HTML, &[], None, opts, false, &[])
            .ok()?;
    if !matches!(response.status_code, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    redirect_release_doc(&response.location)
}
pub(crate) fn still_latest(tag: &str, proxy: Option<String>) -> bool {
    let opts = HttpRequestOptions {
        timeout_ms: 5000,
        max_response_bytes: 1024 * 1024,
        proxy_url: proxy,
        ..Default::default()
    };
    latest(&opts, &mut None).is_some_and(|doc| doc["tag_name"] == tag)
}
fn fetch_manifest_state_for_release(
    sums_url: &str,
    sig_url: &str,
    asset_name: &str,
    state: &mut AuthoritativeManifestState,
) {
    if state.expected_sha256.is_empty()
        && is_trusted_release_download_url(sums_url)
        && let Ok(r) = http_client::http_request("GET", sums_url, &[], None, 8_000, 1024 * 1024)
        && (200..300).contains(&r.status_code)
        && let Ok(txt) = String::from_utf8(r.body)
        && let Some(sha) = extract_expected_sha256_for_asset(&txt, asset_name)
    {
        state.sums_body = txt;
        state.expected_sha256 = sha;
    }
    if !state.ed25519_sig_present
        && !state.ed25519_sig_not_found
        && is_trusted_release_download_url(sig_url)
    {
        match http_client::http_request("GET", sig_url, &[], None, 8_000, 64 * 1024) {
            Ok(r) => match classify_manifest_http_fetch(true, u32::from(r.status_code)) {
                ManifestFetchStatus::Ok => {
                    if let Ok(sig_txt) = String::from_utf8(r.body) {
                        state.sig_body = sig_txt;
                        state.ed25519_sig_present = true;
                        state.ed25519_sig_fetch_transient_failure = false;
                        if !state.sums_body.is_empty() {
                            match personal::verify_manifest(
                                state.sums_body.as_bytes(),
                                &state.sig_body,
                            ) {
                                Ok(kid) => {
                                    state.ed25519_sig_valid = true;
                                    state.ed25519_key_id = kid;
                                    state.ed25519_fail_reason.clear();
                                }
                                Err(err) => {
                                    state.ed25519_sig_valid = false;
                                    state.ed25519_fail_reason = err;
                                }
                            }
                        }
                    }
                }
                ManifestFetchStatus::NotFound => {
                    state.ed25519_sig_not_found = true;
                }
                ManifestFetchStatus::TransientError => {
                    state.ed25519_sig_fetch_transient_failure = true;
                }
            },
            Err(_) => {
                state.ed25519_sig_fetch_transient_failure = true;
            }
        }
    }
}

fn find_asset_url(release: &Value, name: &str) -> Option<String> {
    let tag = release["tag_name"].as_str()?;
    let expected = personal::asset_url(tag, name);
    let mut matching = release["assets"]
        .as_array()?
        .iter()
        .filter(|asset| asset["name"] == name);
    let asset = matching.next()?;
    if matching.next().is_some()
        || asset["browser_download_url"] != expected
        || !personal::trusted_asset(&expected)
    {
        return None;
    }
    Some(expected)
}

impl UpdateCheckProvider for HttpUpdateCheckProvider {
    fn check(&self, force: bool, current: &UpdateStateSnapshot) -> UpdateStateSnapshot {
        let mut next = current.clone();
        let current_version = CURRENT_APP_VERSION;
        if std::env::var_os("TOOLS3000_DISABLE_UPDATE_CHECK")
            .and_then(|s| s.into_string().ok())
            .is_some_and(|v| v.trim() == "1")
        {
            return next;
        }
        if self.compliance.is_airgap_mode_enabled(&self.config) {
            next.status = "airgapBlocked".to_string();
            return next;
        }
        let check_enabled = self.config.get_or("/general/checkUpdates", true);
        if !force && !check_enabled {
            return next;
        }

        next = UpdateStateSnapshot::default();
        let auto_download = self.config.get_or("/general/autoDownloadUpdates", true);
        let dismissed = self
            .config
            .get_or("/update/dismissedVersion", String::new());
        let proxy_url = self.config.get_value("/network/proxyUrl").and_then(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        let http_opts = HttpRequestOptions {
            timeout_ms: 8_000,
            max_response_bytes: 1024 * 1024,
            user_agent: Some("Tools3000/1.7 (UpdateChecker)".to_string()),
            proxy_url: proxy_url.clone(),
            ..Default::default()
        };

        let mut guard = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let Some(rel_json) = latest(&http_opts, &mut guard) else {
            next.status = "error".into();
            next.error = "update_check_failed".into();
            return next;
        };
        drop(guard);
        let effective_ver = rel_json["tag_name"].as_str().unwrap_or_default().to_owned();
        next.latest_version = effective_ver.clone();
        next.release_url = format!("{}/tag/{effective_ver}", personal::RELEASES);
        next.release_notes = rel_json["body"].as_str().unwrap_or_default().to_owned();
        if !force
            && !dismissed.is_empty()
            && normalize_strict_release_tag(&dismissed) == effective_ver
        {
            next.has_update = false;
            next.status = "dismissed".to_string();
            next.ready_to_install = false;
            return next;
        }
        if !is_newer_strict_release_semver(&effective_ver, current_version) {
            next.has_update = false;
            next.status = "upToDate".to_string();
            next.ready_to_install = false;
            return next;
        }

        next.has_update = true;
        next.latest_version = effective_ver;
        next.status = "available".to_string();
        next.ready_to_install = false;

        let asset_name = personal::package_name(&next.latest_version);
        let Some(dl_url) = find_asset_url(&rel_json, &asset_name).filter(|_| {
            find_asset_url(&rel_json, personal::SUMS).is_some()
                && find_asset_url(&rel_json, personal::SIGNATURE).is_some()
        }) else {
            next.verification_detail = "manualDownload".into();
            return next;
        };
        {
            next.asset_name = asset_name.clone();
            next.download_url = dl_url.clone();
            let _ = self
                .config
                .set_value("/update/downloadUrl", json!(dl_url.clone()));

            if auto_download && is_trusted_release_download_url(&dl_url) {
                let updates_dir = self.data_dir.join("updates");
                let _ = std::fs::create_dir_all(&updates_dir);
                let dest = updates_dir.join(&asset_name);
                let part_path = updates_dir.join(format!("{asset_name}.part"));

                let sums_url = find_asset_url(&rel_json, "SHA256SUMS.txt");
                let sig_url = find_asset_url(&rel_json, "SHA256SUMS.txt.sig");
                if let (Some(su), Some(sigu)) = (sums_url, sig_url) {
                    let mut manifest_state = AuthoritativeManifestState::default();
                    fetch_manifest_state_for_release(&su, &sigu, &asset_name, &mut manifest_state);

                    if manifest_state.ed25519_sig_present && !manifest_state.ed25519_sig_valid {
                        t3k_warn!(
                            "[WARN] 更新清单 Ed25519 验签失败，拒绝自动下载版本 {}",
                            next.latest_version
                        );
                        next.status = "signatureInvalid".to_string();
                        next.ready_to_install = false;
                        next.error = if manifest_state.ed25519_fail_reason.is_empty() {
                            "ed25519_invalid".to_string()
                        } else {
                            manifest_state.ed25519_fail_reason
                        };
                        next.verification_detail = next.error.clone();
                        return next;
                    }

                    let mirror_enabled = false;
                    let mirrors = build_update_download_mirrors(&dl_url, mirror_enabled);
                    let dl_opts = ResilientDownloadOptions {
                        user_agent: "Tools3000/1.7 (AutoUpdateDownloader)".to_string(),
                        proxy_url,
                        max_file_bytes: 512 * 1024 * 1024,
                        ..Default::default()
                    };
                    let cancel = DownloadCancelToken::new();
                    let dl_out = download_to_part_file(
                        &mirrors,
                        &part_path,
                        &dl_opts,
                        Some(&cancel),
                        |_| {},
                    );
                    if dl_out.success {
                        if needs_manifest_or_signature_fetch(&manifest_state) {
                            fetch_manifest_state_for_release(
                                &su,
                                &sigu,
                                &asset_name,
                                &mut manifest_state,
                            );
                        }
                        let actual_sha = compute_file_sha256_hex(&part_path).unwrap_or_default();
                        let sha_checked = !manifest_state.expected_sha256.is_empty();
                        let sha_matched = sha_checked
                            && manifest_state
                                .expected_sha256
                                .eq_ignore_ascii_case(&actual_sha);
                        let is_exe = asset_name.to_ascii_lowercase().ends_with(".exe");
                        let decision = evaluate_update_trust_policy(&UpdateTrustPolicyInput {
                            is_exe,
                            require_signature: true,
                            sha256_checked: sha_checked,
                            sha256_matched: sha_matched,
                            ed25519_sig_present: manifest_state.ed25519_sig_present,
                            ed25519_sig_valid: manifest_state.ed25519_sig_valid,
                            ed25519_sig_fetch_transient_failure: manifest_state
                                .ed25519_sig_fetch_transient_failure,
                            ed25519_fail_reason: manifest_state.ed25519_fail_reason.clone(),
                            host_tier: HostAuthenticodeTier::Unsigned,
                            target_auth_state: if is_exe {
                                TargetAuthenticodeState::Unsigned
                            } else {
                                TargetAuthenticodeState::NotApplicable
                            },
                            target_auth_reason: String::new(),
                        });

                        if decision.allowed && manifest_state.ed25519_sig_valid && sha_matched {
                            if atomic_move_part_to_dest(&part_path, &dest).is_ok() {
                                let _ = self.config.set_value(
                                    "/update/stagedInstallerPath",
                                    json!(dest.display().to_string()),
                                );
                                next.status = "readyToInstall".to_string();
                                next.ready_to_install = true;
                                next.progress = 100;
                                next.error.clear();
                                next.verification_detail = decision.trust_mode.clone();
                                next.normalize_status();
                                t3k_info!(
                                    "[OK] 自动更新包断点续传并完成 Ed25519 + SHA-256 验签: version={}, file={}",
                                    next.latest_version,
                                    dest.display()
                                );
                            }
                        } else {
                            if !decision.preserve_downloaded_asset {
                                let _ = std::fs::remove_file(&part_path);
                            }
                            next.status = if !decision.error_code.is_empty() {
                                decision.error_code
                            } else if !sha_matched {
                                "checksumMismatch".to_string()
                            } else {
                                "signatureInvalid".to_string()
                            };
                            next.ready_to_install = false;
                            next.error = decision.detail;
                            next.verification_detail = next.error.clone();
                        }
                    }
                } else {
                    t3k_warn!("[WARN] 更新发布缺少 SHA256SUMS.txt / .sig，跳过自动下载");
                }
            }
        }

        next.normalize_status();
        next
    }
}

fn parse_strict_semver_tuple(raw: &str) -> Option<(String, u64, u64, u64, bool)> {
    let norm = normalize_strict_release_tag(raw);
    if norm.is_empty() {
        return None;
    }
    let clean = norm.trim_start_matches(['v', 'V']).to_string();
    let core = clean.split('-').next()?;
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let is_pre = is_strict_prerelease_semver(&clean);
    Some((clean, major, minor, patch, is_pre))
}

pub(crate) fn should_create_pre_upgrade_backup(
    previous_version: &str,
    current_version: &str,
) -> bool {
    let Some((prev_clean, prev_major, prev_minor, _, _)) = parse_strict_semver_tuple(previous_version)
    else {
        return false;
    };
    let Some((cur_clean, cur_major, cur_minor, _, cur_is_pre)) =
        parse_strict_semver_tuple(current_version)
    else {
        return false;
    };
    if prev_clean == cur_clean {
        return false;
    }
    cur_major != prev_major || cur_minor != prev_minor || cur_is_pre
}

pub(crate) fn ensure_pre_upgrade_cold_backup_for_versions(
    data_dir: &Path,
    previous_version: &str,
    current_version: &str,
) {
    if !should_create_pre_upgrade_backup(previous_version, current_version) {
        return;
    }
    let Some((prev_clean, ..)) = parse_strict_semver_tuple(previous_version) else {
        return;
    };
    let Some((cur_clean, ..)) = parse_strict_semver_tuple(current_version) else {
        return;
    };

    let backup_dir = data_dir
        .join("backups")
        .join(format!("pre-upgrade-v{prev_clean}-to-v{cur_clean}"));
    let meta_path = backup_dir.join("backup_meta.json");
    if meta_path.is_file() {
        return;
    }

    const MAX_BACKUP_FILE_BYTES: u64 = 32 * 1024 * 1024;
    const CANDIDATE_FILES: &[&str] = &[
        "config/config.json",
        "config.json",
        "clipboard/clipboard.db",
        "clipboard/history.bin",
        "clipboard/index.json",
        "todo/todo.db",
    ];

    let mut copied_files = Vec::new();
    for &rel in CANDIDATE_FILES {
        let src = data_dir.join(rel);
        let Ok(meta) = std::fs::metadata(&src) else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_BACKUP_FILE_BYTES {
            continue;
        }
        let dst = backup_dir.join(rel);
        if let Some(parent) = dst.parent()
            && std::fs::create_dir_all(parent).is_err()
        {
            continue;
        }
        if std::fs::copy(&src, &dst).is_ok() {
            copied_files.push(rel.to_string());
        }
    }

    if copied_files.is_empty() {
        let _ = std::fs::remove_dir_all(&backup_dir);
        return;
    }

    let created_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let meta_doc = json!({
        "schemaVersion": 1,
        "previousVersion": prev_clean,
        "currentVersion": cur_clean,
        "createdUnix": created_unix,
        "files": copied_files,
    });
    if let Ok(raw) = serde_json::to_string_pretty(&meta_doc)
        && let Err(err) = atomic_write_str(&meta_path, &raw)
    {
        t3k_warn!("[WARN] 写入预升级冷备份元数据失败: {err}");
    } else {
        t3k_info!(
            "[OK] 已生成跨版本预升级冷备份: {}",
            backup_dir.display()
        );
    }
}

pub(crate) fn ensure_startup_pre_upgrade_cold_backup(data_dir: &Path, config: &ConfigStore) {
    let prev = config.get_or(t3k_update::constants::CFG_LAST_SEEN_VERSION, String::new());
    if prev.trim().is_empty() {
        return;
    }
    ensure_pre_upgrade_cold_backup_for_versions(data_dir, &prev, CURRENT_APP_VERSION);
}

#[cfg(test)]
mod personal_tests {
    use super::*;
    #[test]
    fn etag_reuse_is_limited_to_validated_fork_releases() {
        let mut cache = None;
        let tag = "v1.7.25-custom.3";
        let mut reply = http_client::HttpExtendedResponse {
            status_code: 200,
            ..Default::default()
        };
        reply.headers.insert("etag".into(), "W/\"sample\"".into());
        reply.body=json!({"tag_name":tag,"html_url":format!("{}/tag/{tag}",personal::RELEASES),"draft":false,"prerelease":false,"assets":[]}).to_string().into_bytes();
        let doc = api_release(reply, &mut cache).unwrap();
        let cached = http_client::HttpExtendedResponse {
            status_code: 304,
            ..Default::default()
        };
        assert_eq!(api_release(cached, &mut cache), Some(doc));
        assert!(!valid_etag("\"abc\r\nOther: xyz\""));
        assert!(
            api_release(
                http_client::HttpExtendedResponse {
                    status_code: 304,
                    ..Default::default()
                },
                &mut None
            )
            .is_none()
        );
    }
    #[test]
    fn no_setup_mirror_or_mismatched_version() {
        let tag = "v1.7.25-custom.3";
        let name = personal::package_name(tag);
        let mut doc = json!({"tag_name":tag,"assets":[{"name":name,"browser_download_url":personal::asset_url(tag,&name)}]});
        assert!(find_asset_url(&doc, &name).is_some());
        doc["assets"][0]["browser_download_url"] =
            json!(personal::asset_url("v1.7.25-custom.2", &name));
        assert!(find_asset_url(&doc, &name).is_none());
        doc["assets"][0]["browser_download_url"] = json!(
            "https://github.com/yuan278501381/Tools3000/releases/download/v1.7.25/Tools3000.exe"
        );
        assert!(find_asset_url(&doc, &name).is_none());
    }
    #[test]
    fn redirect_fallback_derives_trusted_portable_and_signature_assets() {
        let tag = "v1.7.26-custom.4";
        let loc = format!("{}/tag/{tag}", personal::RELEASES);
        let doc = redirect_release_doc(&loc).expect("valid fork redirect");
        let pkg = personal::package_name(tag);
        assert_eq!(
            find_asset_url(&doc, &pkg).as_deref(),
            Some(personal::asset_url(tag, &pkg).as_str())
        );
        assert_eq!(
            find_asset_url(&doc, personal::SUMS).as_deref(),
            Some(personal::asset_url(tag, personal::SUMS).as_str())
        );
        assert_eq!(
            find_asset_url(&doc, personal::SIGNATURE).as_deref(),
            Some(personal::asset_url(tag, personal::SIGNATURE).as_str())
        );
        assert!(
            redirect_release_doc("https://github.com/yuan278501381/Tools3000/releases/tag/v1.7.26")
                .is_none()
        );
    }
}
