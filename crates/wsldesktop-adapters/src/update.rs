use serde::Deserialize;
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    ports::{ReleaseInfo, UpdateCheckerPort, UpdateRequest},
};

const RESPONSE_LIMIT: usize = 1024 * 1024;
const RELEASE_URL: &str = "https://github.com/huanghanye0/wsldesktop/releases/tag/";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
}

pub fn parse_release_response(
    bytes: &[u8],
    request: &UpdateRequest,
) -> DomainResult<Option<ReleaseInfo>> {
    if bytes.len() > RESPONSE_LIMIT {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let current = semver::Version::parse(&request.current_version)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Response {
        One(Release),
        Many(Vec<Release>),
    }
    let releases = match serde_json::from_slice(bytes)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?
    {
        Response::One(release) => vec![release],
        Response::Many(releases) => releases,
    };
    Ok(releases
        .into_iter()
        .filter_map(|release| {
            let version = semver::Version::parse(
                release
                    .tag_name
                    .strip_prefix('v')
                    .unwrap_or(&release.tag_name),
            )
            .ok()?;
            let prerelease = release.prerelease || !version.pre.is_empty();
            if release.draft
                || (prerelease && !request.include_prerelease)
                || !version.cmp_precedence(&current).is_gt()
                || release.html_url.strip_prefix(RELEASE_URL) != Some(release.tag_name.as_str())
            {
                return None;
            }
            Some((version, release, prerelease))
        })
        .max_by(|a, b| a.0.cmp_precedence(&b.0))
        .map(|(version, release, prerelease)| {
            let mut result = ReleaseInfo::default();
            result.version = version.to_string();
            result.url = release.html_url;
            result.notes = release.body.unwrap_or_default();
            result.is_prerelease = prerelease;
            result
        }))
}

pub struct NativeUpdateChecker;
impl UpdateCheckerPort for NativeUpdateChecker {
    fn check(&self, request: &UpdateRequest) -> DomainResult<Option<ReleaseInfo>> {
        semver::Version::parse(&request.current_version)
            .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
        #[cfg(windows)]
        {
            parse_release_response(&windows::fetch(request)?, request)
        }
        #[cfg(not(windows))]
        {
            let _ = request;
            crate::unsupported()
        }
    }
}

#[cfg(windows)]
mod windows;
