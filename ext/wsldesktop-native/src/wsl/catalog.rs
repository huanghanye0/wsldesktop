//! Microsoft WSL online distribution catalog fetching and parsing.

use std::time::Duration;

use crate::api::OnlineDistro;

const CATALOG_URL: &str =
    "https://raw.githubusercontent.com/microsoft/WSL/master/distributions/DistributionInfo.json";
const ALLOWED_HTTPS_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_CATALOG_BYTES: u64 = 1024 * 1024;

/// Verifies an HTTPS URL points to an allowlisted host.
pub fn validate_allowlisted_https_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "ERR_NETWORK: only https:// URLs are allowed".to_owned())?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let bare_host = host.split(':').next().unwrap_or("");
    if ALLOWED_HTTPS_HOSTS.contains(&bare_host) {
        Ok(())
    } else {
        Err(format!(
            "ERR_NETWORK: host `{bare_host}` is not in allowlist"
        ))
    }
}

/// Fetches Microsoft's online WSL distribution catalog (`DistributionInfo.json`).
pub fn fetch_online_catalog() -> Result<Vec<OnlineDistro>, String> {
    validate_allowlisted_https_url(CATALOG_URL)?;
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .build(),
    );
    let mut resp = agent
        .get(CATALOG_URL)
        .call()
        .map_err(|e| format!("ERR_NETWORK: failed to fetch catalog: {e}"))?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_CATALOG_BYTES)
        .read_to_vec()
        .map_err(|e| format!("ERR_NETWORK: failed to read catalog body: {e}"))?;
    let json: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("ERR_NETWORK: invalid catalog JSON: {e}"))?;
    Ok(parse_online_catalog_json(
        &json,
        cfg!(target_arch = "aarch64"),
    ))
}

/// Parses Microsoft `DistributionInfo.json` for either `x86_64` or `aarch64`.
pub fn parse_online_catalog_json(json: &serde_json::Value, is_arm64: bool) -> Vec<OnlineDistro> {
    let mut out = Vec::new();
    if let Some(modern_groups) = json.get("ModernDistributions").and_then(|v| v.as_object()) {
        for (_family, items) in modern_groups {
            let Some(arr) = items.as_array() else {
                continue;
            };
            for item in arr {
                let name = item
                    .get("Name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                if name.is_empty() {
                    continue;
                }
                let friendly = item
                    .get("FriendlyName")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&name)
                    .to_owned();
                let arch_obj = if is_arm64 {
                    item.get("Arm64Url")
                } else {
                    item.get("Amd64Url")
                };
                let url = arch_obj
                    .and_then(|o| o.get("Url"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let sha256 = arch_obj
                    .and_then(|o| o.get("Sha256"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                let is_default = item
                    .get("Default")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if url.is_some() {
                    out.push(OnlineDistro {
                        name,
                        friendly_name: friendly,
                        package_kind: "modern".to_owned(),
                        url,
                        sha256,
                        package_family_name: None,
                        is_default,
                    });
                }
            }
        }
    }
    if let Some(legacy) = json.get("Distributions").and_then(|v| v.as_array()) {
        for item in legacy {
            let name = item
                .get("Name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            if name.is_empty() || out.iter().any(|o| o.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            let friendly = item
                .get("FriendlyName")
                .and_then(|v| v.as_str())
                .unwrap_or(&name)
                .to_owned();
            let pfn = item
                .get("PackageFamilyName")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let url = if is_arm64 {
                item.get("Arm64Url").or_else(|| item.get("Amd64Url"))
            } else {
                item.get("Amd64Url")
            }
            .and_then(|v| v.as_str())
            .map(str::to_owned);
            out.push(OnlineDistro {
                name,
                friendly_name: friendly,
                package_kind: "legacy".to_owned(),
                url,
                sha256: None,
                package_family_name: pfn,
                is_default: false,
            });
        }
    }
    out
}
