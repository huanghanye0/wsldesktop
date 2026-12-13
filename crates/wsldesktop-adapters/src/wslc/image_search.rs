use crate::{http_agent, http_error};
use serde::Deserialize;
use std::{io::Read, time::Duration};
use wsldesktop_core::{
    error::{DomainError, DomainResult, ErrorKind},
    wslc::resources::ImageSearchResult,
};

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const PAGE_SIZE: usize = 12;

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<SearchEntry>,
}

#[derive(Deserialize)]
struct SearchEntry {
    repo_name: String,
    #[serde(default)]
    short_description: String,
    #[serde(default)]
    star_count: u64,
    #[serde(default)]
    is_official: bool,
}

pub(super) fn search_images(query: &str) -> DomainResult<Vec<ImageSearchResult>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let encoded = percent_encode(trimmed);
    let url = format!(
        "https://hub.docker.com/v2/search/repositories/?query={encoded}&page_size={PAGE_SIZE}"
    );
    let response = http_agent(Some(Duration::from_secs(12)), Duration::from_secs(8))
        .get(&url)
        .call()
        .map_err(http_error)?;
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take((MAX_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| DomainError::new(ErrorKind::CommandFailed))?;
    parse_search_response(&bytes)
}

pub fn parse_search_response(bytes: &[u8]) -> DomainResult<Vec<ImageSearchResult>> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(DomainError::new(ErrorKind::SerializationFailed));
    }
    let parsed: SearchResponse = serde_json::from_slice(bytes)
        .map_err(|_| DomainError::new(ErrorKind::SerializationFailed))?;
    Ok(parsed
        .results
        .into_iter()
        .filter(|entry| !entry.repo_name.trim().is_empty())
        .map(|entry| ImageSearchResult {
            name: entry.repo_name,
            description: entry.short_description,
            star_count: entry.star_count,
            is_official: entry.is_official,
        })
        .collect())
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_hub_search_response() {
        let json = br#"{"count":2,"results":[{"repo_name":"nginx","short_description":"Official build of Nginx.","star_count":21447,"is_official":true},{"repo_name":"bitnami/nginx","short_description":"Bitnami Nginx","star_count":210,"is_official":false}]}"#;
        let results = parse_search_response(json).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].name, "nginx");
        assert!(results[0].is_official);
        assert_eq!(results[0].star_count, 21447);
        assert_eq!(results[1].name, "bitnami/nginx");
        assert!(!results[1].is_official);
    }

    #[test]
    fn percent_encodes_query_special_characters() {
        assert_eq!(percent_encode("rust/fs latest"), "rust%2Ffs%20latest");
    }
}
