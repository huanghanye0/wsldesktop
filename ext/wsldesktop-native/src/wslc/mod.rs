//! WSLC discovery, session accessibility checks, Docker Hub search, and registry credential metadata.

pub mod actions;
pub mod resources;
pub mod stream;

use std::path::PathBuf;
use std::time::Duration;

use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use semver::Version;
use serde_json::Value as JsonValue;

use crate::api::{ImageSearchResult, RegistryCredential, WslcSession, WslcSnapshot};
use crate::config::yaml::WslcSettingsDocument;
use crate::platform::{current_user, run_hidden_command, system32_path};
use crate::runtime::command::{CommandLogRing, CommandOrigin, with_origin};
use crate::runtime::settings::unix_now_ms;
use crate::wsl::parse_loose_semver;

const QUERY_ENCODE: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'&')
    .add(b'=')
    .add(b'+');
const MIN_WSLC_VERSION: (u64, u64, u64) = (3, 0, 1);
const MAX_HUB_SEARCH_BYTES: u64 = 512 * 1024;

/// Locates `wslc.exe` in `PATH`, `%ProgramFiles%\WSL\`, or `%SystemRoot%\System32\`.
pub fn locate_wslc() -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("wslc.exe");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        let candidate = PathBuf::from(pf).join("WSL").join("wslc.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    let sys = system32_path("wslc.exe");
    if sys.exists() {
        return Some(sys);
    }
    None
}

/// Classifies known WSLC error codes into environment status values.
pub fn classify_wslc_error(text: &str) -> (&'static str, String) {
    let upper = text.to_ascii_uppercase();
    if upper.contains("WSLC_E_CONTAINER_DISABLED")
        || upper.contains("WSLC_E_REGISTRY_BLOCKED_BY_POLICY")
    {
        ("disabled", text.trim().to_owned())
    } else if upper.contains("WSLC_E_RUNTIME_UPDATE_NEEDED")
        || upper.contains("WSLC_E_SDK_UPDATE_NEEDED")
    {
        ("unsupportedVersion", text.trim().to_owned())
    } else if upper.contains("RPC_S_SERVER_UNAVAILABLE")
        || upper.contains("REGDB_E_CLASSNOTREG")
        || upper.contains("CO_E_SERVER_EXEC_FAILURE")
    {
        ("serviceUnavailable", text.trim().to_owned())
    } else if upper.contains("ERROR_ELEVATION_REQUIRED") || upper.contains("E_ACCESSDENIED") {
        ("permissionDenied", text.trim().to_owned())
    } else if upper.contains("WSLC_E_SESSION_NOT_FOUND") {
        ("ERR_WSLC_SESSION_NOT_FOUND", text.trim().to_owned())
    } else {
        ("error", text.trim().to_owned())
    }
}

/// Checks if a session owned by `creator_pid` is accessible under the current user token.
#[cfg(windows)]
fn is_process_owner_accessible(creator_pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if creator_pid == 0 {
        return true;
    }

    fn token_user_buf(token: HANDLE) -> Option<Vec<u8>> {
        let mut needed = 0u32;
        unsafe {
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        }
        if needed == 0 {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr() as *mut _),
                needed,
                &mut needed,
            )
            .ok()?;
        }
        Some(buf)
    }

    unsafe {
        let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, creator_pid) else {
            return false;
        };
        let mut proc_tok = HANDLE::default();
        let ok_pt = OpenProcessToken(proc_h, TOKEN_QUERY, &mut proc_tok).is_ok();
        let _ = CloseHandle(proc_h);
        if !ok_pt {
            return false;
        }
        let mut cur_tok = HANDLE::default();
        let ok_ct = OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut cur_tok).is_ok();
        if !ok_ct {
            let _ = CloseHandle(proc_tok);
            return false;
        }
        let res = match (token_user_buf(proc_tok), token_user_buf(cur_tok)) {
            (Some(pb), Some(cb)) => {
                let ps = &*(pb.as_ptr() as *const TOKEN_USER);
                let cs = &*(cb.as_ptr() as *const TOKEN_USER);
                EqualSid(ps.User.Sid, cs.User.Sid).is_ok()
            }
            _ => false,
        };
        let _ = CloseHandle(proc_tok);
        let _ = CloseHandle(cur_tok);
        res
    }
}

#[cfg(not(windows))]
fn is_process_owner_accessible(_creator_pid: u32) -> bool {
    false
}

/// Performs zero-wake WSLC environment discovery (`version` + `system info`).
pub fn discover(log_ring: &CommandLogRing) -> WslcSnapshot {
    let Some(exe) = locate_wslc() else {
        return WslcSnapshot {
            status: "notInstalled".to_owned(),
            updated_at: unix_now_ms(),
            ..Default::default()
        };
    };
    let exe_str = exe.display().to_string();

    let (ver_res, info_res) = std::thread::scope(|s| {
        let exe1 = exe_str.clone();
        let h1 = s.spawn(move || {
            let v_args = vec![
                "version".to_owned(),
                "--format".to_owned(),
                "json".to_owned(),
            ];
            with_origin(CommandOrigin::BackgroundProbe, || {
                run_hidden_command(
                    log_ring,
                    "wslc",
                    &exe1,
                    &v_args,
                    None,
                    None,
                    Duration::from_secs(10),
                    None,
                    None,
                )
            })
        });
        let exe2 = exe_str.clone();
        let h2 = s.spawn(move || {
            let i_args = vec![
                "system".to_owned(),
                "info".to_owned(),
                "--format".to_owned(),
                "json".to_owned(),
            ];
            with_origin(CommandOrigin::BackgroundProbe, || {
                run_hidden_command(
                    log_ring,
                    "wslc",
                    &exe2,
                    &i_args,
                    None,
                    None,
                    Duration::from_secs(10),
                    None,
                    None,
                )
            })
        });
        (
            h1.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
            h2.join()
                .unwrap_or_else(|_| Err("probe panicked".to_owned())),
        )
    });

    let mut snap = WslcSnapshot {
        status: "standby".to_owned(),
        updated_at: unix_now_ms(),
        ..Default::default()
    };

    if let Ok(out) = ver_res {
        if out.success()
            && let Ok(v) = serde_json::from_str::<JsonValue>(&out.stdout)
        {
            snap.client_version = v
                .pointer("/Client/Version")
                .and_then(|x| x.as_str())
                .map(str::to_owned);
        } else if !out.stderr.trim().is_empty() {
            let (st, diag) = classify_wslc_error(&out.stderr);
            snap.status = st.to_owned();
            snap.diagnostic = Some(diag);
            return snap;
        }
    }

    if let Some(parsed) = parse_loose_semver(snap.client_version.as_deref())
        && parsed < Version::new(MIN_WSLC_VERSION.0, MIN_WSLC_VERSION.1, MIN_WSLC_VERSION.2)
    {
        snap.status = "unsupportedVersion".to_owned();
        snap.diagnostic = Some(format!(
            "WSLC {} is older than minimum required 3.0.1",
            snap.client_version.as_deref().unwrap_or("unknown")
        ));
        return snap;
    }

    match info_res {
        Ok(out) if out.success() => {
            if let Ok(json) = serde_json::from_str::<JsonValue>(&out.stdout) {
                if snap.client_version.is_none() {
                    snap.client_version = json
                        .pointer("/Client/Version")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned);
                }
                snap.settings_file = json
                    .pointer("/Client/SettingsFile")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
                snap.server_version = json
                    .pointer("/Server/SessionManagerVersion")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);

                let expected_default = format!("wslc-cli-{}", current_user().to_ascii_lowercase());
                if let Some(arr) = json.pointer("/Server/Sessions").and_then(|v| v.as_array()) {
                    for s in arr {
                        let name = s
                            .get("Name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned();
                        let id = s.get("ID").and_then(|v| v.as_u64()).unwrap_or(0);
                        let pid = s.get("CreatorPid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                        let is_default = name.to_ascii_lowercase() == expected_default;
                        let accessible = is_default || is_process_owner_accessible(pid);
                        snap.sessions.push(WslcSession {
                            id,
                            name,
                            creator_pid: pid,
                            is_accessible: accessible,
                            is_default,
                        });
                    }
                }
                snap.status = if snap.sessions.is_empty() {
                    "standby".to_owned()
                } else {
                    "ready".to_owned()
                };
            } else {
                snap.status = "error".to_owned();
                snap.diagnostic = Some(format!(
                    "failed to parse `wslc system info` JSON: {}",
                    out.stdout.trim()
                ));
            }
        }
        Ok(out) => {
            let combined = format!("{}\n{}", out.stdout, out.stderr);
            let (st, diag) = classify_wslc_error(&combined);
            snap.status = if st.starts_with("ERR_") {
                "error".to_owned()
            } else {
                st.to_owned()
            };
            snap.diagnostic = Some(diag);
        }
        Err(err) => {
            snap.status = "serviceUnavailable".to_owned();
            snap.diagnostic = Some(err);
        }
    }

    snap
}

/// Searches Docker Hub repositories (`hub.docker.com` allowlist, 512 KiB cap).
pub fn search_images(query: &str) -> Result<Vec<ImageSearchResult>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let encoded = utf8_percent_encode(trimmed, QUERY_ENCODE).to_string();
    let url =
        format!("https://hub.docker.com/v2/search/repositories/?query={encoded}&page_size=12");
    let agent = ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .max_redirects(0)
            .build(),
    );
    let mut resp = agent
        .get(&url)
        .call()
        .map_err(|e| format!("ERR_NETWORK: Docker Hub search failed: {e}"))?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_HUB_SEARCH_BYTES)
        .read_to_vec()
        .map_err(|e| format!("ERR_NETWORK: failed to read Docker Hub response: {e}"))?;
    let json: JsonValue = serde_json::from_slice(&bytes)
        .map_err(|e| format!("ERR_NETWORK: invalid Docker Hub JSON: {e}"))?;
    Ok(parse_docker_hub_results(&json))
}

/// Parses Docker Hub repository search JSON payload.
pub fn parse_docker_hub_results(json: &JsonValue) -> Vec<ImageSearchResult> {
    let mut out = Vec::new();
    if let Some(arr) = json.get("results").and_then(|v| v.as_array()) {
        for item in arr {
            let repo_name = item
                .get("repo_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            if repo_name.is_empty() {
                continue;
            }
            out.push(ImageSearchResult {
                repo_name,
                description: item
                    .get("short_description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
                star_count: item.get("star_count").and_then(|v| v.as_u64()).unwrap_or(0),
                is_official: item
                    .get("is_official")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            });
        }
    }
    out
}

/// Reads stored registry credential metadata without reading passwords or waking WSLC sessions.
pub fn registry_credentials(settings_file: Option<&str>) -> Vec<RegistryCredential> {
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let settings_path = settings_file
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            local_app
                .as_ref()
                .map(|d| d.join("wslc").join("settings.yaml"))
        });
    let store_mode = settings_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|raw| {
            let doc = WslcSettingsDocument::parse(&raw);
            doc.values
                .get("credentialStore")
                .cloned()
                .unwrap_or_else(|| "wincred".to_owned())
        })
        .unwrap_or_else(|| "wincred".to_owned());

    let mut creds = if store_mode.eq_ignore_ascii_case("file") {
        local_app
            .map(|d| read_file_credentials(&d.join("wslc").join("registry-credentials.json")))
            .unwrap_or_default()
    } else {
        read_wincred_metadata()
    };
    creds.sort_by_key(|c| c.server.to_ascii_lowercase());
    creds
}

fn read_file_credentials(path: &std::path::Path) -> Vec<RegistryCredential> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<JsonValue>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let entries = json
        .get("Credentials")
        .or_else(|| json.get("credentials"))
        .and_then(|v| v.as_object());
    if let Some(map) = entries {
        for (server, val) in map {
            let username = val
                .get("UserName")
                .or_else(|| val.get("username"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_owned();
            let display = val
                .get("DisplayName")
                .or_else(|| val.get("displayName"))
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            out.push(RegistryCredential {
                server: server.clone(),
                username,
                display_name: display,
                store: "file".to_owned(),
            });
        }
    }
    out
}

#[cfg(windows)]
fn read_wincred_metadata() -> Vec<RegistryCredential> {
    use windows::Win32::Security::Credentials::{CREDENTIALW, CredEnumerateW, CredFree};
    use windows::core::w;

    let mut count = 0u32;
    let mut creds_ptr: *mut *mut CREDENTIALW = std::ptr::null_mut();
    let ok = unsafe { CredEnumerateW(w!("wslc-credential/*"), None, &mut count, &mut creds_ptr) };
    if ok.is_err() || creds_ptr.is_null() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(count as usize);
    unsafe {
        let slice = std::slice::from_raw_parts(creds_ptr, count as usize);
        for &ptr in slice {
            if ptr.is_null() {
                continue;
            }
            let c = &*ptr;
            // Read only TargetName and UserName metadata; never touch CredentialBlob.
            let target = if !c.TargetName.is_null() {
                c.TargetName.to_string().unwrap_or_default()
            } else {
                String::new()
            };
            let username = if !c.UserName.is_null() {
                c.UserName.to_string().unwrap_or_default()
            } else {
                String::new()
            };
            let server = target
                .strip_prefix("wslc-credential/")
                .unwrap_or(&target)
                .to_owned();
            if !server.is_empty() {
                out.push(RegistryCredential {
                    server,
                    username,
                    display_name: None,
                    store: "wincred".to_owned(),
                });
            }
        }
        CredFree(creds_ptr as *const _);
    }
    out
}

#[cfg(not(windows))]
fn read_wincred_metadata() -> Vec<RegistryCredential> {
    Vec::new()
}
