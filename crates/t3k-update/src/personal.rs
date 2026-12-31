//! Personal edition release coordinates and strict version-to-asset binding.
use crate::parse_strict_semver;

pub const API: &str = "https://api.github.com/repos/wy122804912/Tools3000/releases/latest";
pub const RELEASES: &str = "https://github.com/wy122804912/Tools3000/releases";
pub const HTML: &str = "https://github.com/wy122804912/Tools3000/releases/latest";
pub const SUMS: &str = "SHA256SUMS.txt";
pub const SIGNATURE: &str = "SHA256SUMS.txt.sig";

pub fn valid_tag(tag: &str) -> bool {
    parse_strict_semver(tag)
        .is_some_and(|v| v.custom_revision > 0 && tag == format!("v{}", v.canonical))
}
pub fn tag_from_location(location: &str) -> Option<&str> {
    let suffix = location
        .strip_prefix("https://github.com")
        .unwrap_or(location);
    let tag = suffix.strip_prefix("/wy122804912/Tools3000/releases/tag/")?;
    valid_tag(tag).then_some(tag)
}
pub fn package_name(tag: &str) -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    format!("Tools3000-{tag}-win-{arch}-portable.zip")
}
pub fn asset_url(tag: &str, name: &str) -> String {
    format!("{RELEASES}/download/{tag}/{name}")
}
pub fn trusted_asset(url: &str) -> bool {
    let Some((tag, name)) = url
        .strip_prefix(RELEASES)
        .and_then(|s| s.strip_prefix("/download/"))
        .and_then(|s| s.split_once('/'))
    else {
        return false;
    };
    valid_tag(tag) && (matches!(name, SUMS | SIGNATURE) || name == package_name(tag))
}
/// A fork signing key is part of the build, never loaded from mutable
/// settings, the process environment or the downloaded release itself.
pub const PUBLIC_KEY: Option<&str> = option_env!("TOOLS3000_PERSONAL_ED25519_PUBLIC_KEY_HEX");
pub fn verify_manifest(bytes: &[u8], sig: &str) -> Result<String, String> {
    let key = PUBLIC_KEY.ok_or("missing_personal_signing_key")?;
    crate::verify_release_manifest_with_key(bytes, sig, "", key)
        .map(|_| "personal".into())
        .map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CURRENT_APP_VERSION, is_newer_strict_release_semver, is_strict_prerelease_semver};
    #[test]
    fn revision_is_stable_and_numeric() {
        assert!(!is_strict_prerelease_semver(CURRENT_APP_VERSION));
        assert!(valid_tag(&format!("v{CURRENT_APP_VERSION}")));
        assert!(is_newer_strict_release_semver(
            "v1.7.25-custom.10",
            "1.7.25-custom.9"
        ));
        assert!(is_newer_strict_release_semver("v1.7.25-custom.1", "1.7.25"));
        assert!(is_newer_strict_release_semver(
            "1.7.26-custom.1",
            "1.7.25-custom.10"
        ));
        for bad in [
            "1.7.25-custom.1",
            "v1.7.25",
            "v1.7.25-custom.01",
            "v1.7.25-custom.0",
            "v1.7.25-beta.1",
            "v1.7.25-custom.2/other",
        ] {
            assert!(!valid_tag(bad));
        }
    }
    #[test]
    fn only_the_same_fork_tag_arch_and_portable_asset() {
        let tag = "v1.7.25-custom.3";
        let name = package_name(tag);
        let url = asset_url(tag, &name);
        assert!(trusted_asset(&url));
        assert!(trusted_asset(&asset_url(tag, SUMS)));
        for other in [
            url.replace("wy122804912", "yuan278501381"),
            url.replace("portable.zip", "setup.exe"),
            url.replace("/download/", "/releases/"),
            format!("{url}?test"),
            format!("https://mirror.test/{url}"),
            asset_url(tag, &package_name("v1.7.25-custom.2")),
        ] {
            assert!(!trusted_asset(&other));
        }
        assert_eq!(
            tag_from_location(&format!("{RELEASES}/tag/{tag}")),
            Some(tag)
        );
        assert!(
            tag_from_location(&format!(
                "https://example.org/wy122804912/Tools3000/releases/tag/{tag}"
            ))
            .is_none()
        );
    }
}
