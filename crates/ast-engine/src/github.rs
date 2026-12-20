//! Hardened public GitHub repository fetcher: strict host allowlist, bounded streaming,
//! in-memory tarball extraction, and file caps. Nothing is written to disk.

use std::io::{Cursor, Read};
use std::time::Duration;

use flate2::read::GzDecoder;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

/// Hosts the fetcher may contact, including redirect targets.
pub const ALLOWED_HOSTS: [&str; 3] = [
    "api.github.com",
    "codeload.github.com",
    "raw.githubusercontent.com",
];

pub const SKIPPED_DIRS: [&str; 8] = [
    "node_modules",
    "dist",
    "build",
    ".next",
    ".svelte-kit",
    "vendor",
    "coverage",
    ".git",
];

pub const SCAN_EXTENSIONS: [&str; 8] = ["ts", "tsx", "js", "jsx", "mjs", "cjs", "svelte", "vue"];

pub const MAX_REDIRECT_HOPS: usize = 2;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Error)]
pub enum FetchError {
    #[error("unsupported repository URL: {0}")]
    InvalidUrl(String),
    #[error("host is not allowed: {0}")]
    DisallowedHost(String),
    #[error("network error: {0}")]
    Http(String),
    #[error("upstream returned status {0}")]
    Status(u16),
    #[error("archive exceeds the compressed size limit")]
    CompressedTooLarge,
    #[error("archive exceeds the entry limit")]
    TooManyEntries,
    #[error("archive exceeds the uncompressed size limit")]
    UncompressedTooLarge,
    #[error("archive is invalid: {0}")]
    Archive(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLimits {
    pub max_compressed_bytes: u64,
    pub max_entries: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_files: usize,
}

impl Default for RepoLimits {
    fn default() -> Self {
        Self {
            max_compressed_bytes: 25 * 1024 * 1024,
            max_entries: 3_000,
            max_file_bytes: 512 * 1024,
            max_total_bytes: 100 * 1024 * 1024,
            max_files: 25,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedRepoUrl {
    pub owner: String,
    pub repo: String,
    pub git_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedArchive {
    pub files: Vec<RepoFile>,
    pub entries_seen: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedRepo {
    pub files: Vec<RepoFile>,
    pub entries_seen: usize,
    pub skipped: usize,
}

/// Accepts only `https://github.com/<owner>/<repo>` with an optional `/tree/<ref>`.
pub fn parse_github_url(input: &str) -> Result<ParsedRepoUrl, FetchError> {
    let trimmed = input.trim();
    if trimmed.contains("..") {
        return Err(FetchError::InvalidUrl(
            "path traversal segments are not allowed".to_owned(),
        ));
    }
    let url = Url::parse(trimmed).map_err(|_| FetchError::InvalidUrl("not a URL".to_owned()))?;
    if url.scheme() != "https" {
        return Err(FetchError::InvalidUrl(
            "only https://github.com URLs are accepted".to_owned(),
        ));
    }
    if url.host_str() != Some("github.com") {
        return Err(FetchError::InvalidUrl("host must be github.com".to_owned()));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(FetchError::InvalidUrl("userinfo is not allowed".to_owned()));
    }
    if url.port().is_some() {
        return Err(FetchError::InvalidUrl(
            "custom ports are not allowed".to_owned(),
        ));
    }
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    if segments.len() < 2 {
        return Err(FetchError::InvalidUrl(
            "expected https://github.com/<owner>/<repo>".to_owned(),
        ));
    }
    let owner = segments[0];
    let repo = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
    validate_owner(owner)?;
    validate_repo(repo)?;
    let git_ref = match segments.get(2) {
        None => None,
        Some(&"tree") if segments.len() >= 4 => Some(segments[3..].join("/")),
        Some(_) => {
            return Err(FetchError::InvalidUrl(
                "only /tree/<ref> paths are accepted".to_owned(),
            ));
        }
    };
    if let Some(git_ref) = &git_ref
        && (git_ref.is_empty() || git_ref.contains("..") || git_ref.len() > 200)
    {
        return Err(FetchError::InvalidUrl("invalid ref".to_owned()));
    }
    Ok(ParsedRepoUrl {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        git_ref,
    })
}

fn validate_owner(owner: &str) -> Result<(), FetchError> {
    let valid = (1..=39).contains(&owner.len())
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && owner
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && owner
            .chars()
            .last()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if valid {
        Ok(())
    } else {
        Err(FetchError::InvalidUrl("invalid owner name".to_owned()))
    }
}

fn validate_repo(repo: &str) -> Result<(), FetchError> {
    let valid = (1..=100).contains(&repo.len())
        && repo != "."
        && repo != ".."
        && !repo.contains("..")
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid {
        Ok(())
    } else {
        Err(FetchError::InvalidUrl("invalid repository name".to_owned()))
    }
}

/// Checks scheme, host allowlist, port, and userinfo on any URL the fetcher would contact.
pub fn validate_host(url: &Url) -> Result<(), FetchError> {
    if url.scheme() != "https" {
        return Err(FetchError::DisallowedHost(format!(
            "scheme {} is not allowed",
            url.scheme()
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(FetchError::DisallowedHost(
            "userinfo is not allowed".to_owned(),
        ));
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err(FetchError::DisallowedHost(
            "custom ports are not allowed".to_owned(),
        ));
    }
    let host = url.host_str().unwrap_or_default();
    if ALLOWED_HOSTS.contains(&host) {
        Ok(())
    } else {
        Err(FetchError::DisallowedHost(host.to_owned()))
    }
}

/// Builds the tarball URL on the fixed GitHub API host.
pub fn tarball_url(parsed: &ParsedRepoUrl) -> Result<Url, FetchError> {
    let mut url = Url::parse("https://api.github.com/")
        .map_err(|error| FetchError::Http(error.to_string()))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| FetchError::InvalidUrl("cannot build API URL".to_owned()))?;
        segments.extend(["repos", &parsed.owner, &parsed.repo, "tarball"]);
        if let Some(git_ref) = &parsed.git_ref {
            segments.extend(git_ref.split('/'));
        }
    }
    validate_host(&url)?;
    Ok(url)
}

/// Streams the tarball with a hard compressed-size cap and extracts it in memory.
pub async fn fetch_repo_files(
    input: &str,
    token: Option<&str>,
    limits: &RepoLimits,
) -> Result<FetchedRepo, FetchError> {
    let parsed = parse_github_url(input)?;
    let url = tarball_url(&parsed)?;

    let client = reqwest::Client::builder()
        .user_agent("mocksmith/0.1")
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECT_HOPS {
                return attempt.error("too many redirects");
            }
            match attempt.url().host_str() {
                Some(host)
                    if ALLOWED_HOSTS.contains(&host) && attempt.url().scheme() == "https" =>
                {
                    attempt.follow()
                }
                _ => attempt.error("redirect target is not allowed"),
            }
        }))
        .build()
        .map_err(|error| FetchError::Http(error.to_string()))?;

    let mut request = client
        .get(url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header(USER_AGENT, "mocksmith/0.1");
    if let Some(token) = token.filter(|value| !value.trim().is_empty()) {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }

    let mut response = request
        .send()
        .await
        .map_err(|error| FetchError::Http(error.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }

    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| FetchError::Http(error.to_string()))?
    {
        if bytes.len() as u64 + chunk.len() as u64 > limits.max_compressed_bytes {
            return Err(FetchError::CompressedTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }

    let limits = limits.clone();
    let archive = tokio::task::spawn_blocking(move || extract_tarball(&bytes, &limits))
        .await
        .map_err(|error| FetchError::Http(error.to_string()))??;
    Ok(FetchedRepo {
        files: archive.files,
        entries_seen: archive.entries_seen,
        skipped: archive.skipped,
    })
}

/// Extracts scan-eligible source files from a gzipped tarball held in memory.
pub fn extract_tarball(bytes: &[u8], limits: &RepoLimits) -> Result<ExtractedArchive, FetchError> {
    let decoder = GzDecoder::new(Cursor::new(bytes));
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|error| FetchError::Archive(error.to_string()))?;

    let mut candidates: Vec<(String, RepoFile)> = Vec::new();
    let mut entries_seen = 0usize;
    let mut skipped = 0usize;
    let mut total_read: u64 = 0;

    for entry in entries {
        let mut entry = entry.map_err(|error| FetchError::Archive(error.to_string()))?;
        entries_seen += 1;
        if entries_seen > limits.max_entries {
            return Err(FetchError::TooManyEntries);
        }
        if !entry.header().entry_type().is_file() {
            skipped += 1;
            continue;
        }
        let raw_path = entry
            .path()
            .map_err(|error| FetchError::Archive(error.to_string()))?
            .to_string_lossy()
            .into_owned();
        let parts: Vec<&str> = raw_path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 2 || parts.iter().any(|part| *part == ".." || *part == ".") {
            skipped += 1;
            continue;
        }
        // GitHub tarballs wrap everything in a single top-level directory.
        let relative_parts = &parts[1..];
        let path = relative_parts.join("/");
        if relative_parts[..relative_parts.len() - 1]
            .iter()
            .any(|dir| SKIPPED_DIRS.contains(dir))
        {
            skipped += 1;
            continue;
        }
        let file_name = relative_parts[relative_parts.len() - 1].to_ascii_lowercase();
        if file_name.starts_with(".env")
            || file_name.ends_with(".pem")
            || file_name.ends_with(".key")
        {
            skipped += 1;
            continue;
        }
        let extension = file_name.rsplit('.').next().unwrap_or("");
        if !SCAN_EXTENSIONS.contains(&extension) {
            skipped += 1;
            continue;
        }
        let size = entry.header().size().unwrap_or(0);
        if size > limits.max_file_bytes {
            skipped += 1;
            continue;
        }
        total_read = total_read.saturating_add(size);
        if total_read > limits.max_total_bytes {
            return Err(FetchError::UncompressedTooLarge);
        }
        let mut content = Vec::with_capacity(size as usize);
        entry
            .by_ref()
            .take(limits.max_file_bytes + 1)
            .read_to_end(&mut content)
            .map_err(|error| FetchError::Archive(error.to_string()))?;
        if content.len() as u64 > limits.max_file_bytes {
            skipped += 1;
            continue;
        }
        let Ok(text) = String::from_utf8(content) else {
            skipped += 1;
            continue;
        };
        candidates.push((
            path.clone(),
            RepoFile {
                path,
                content: text,
            },
        ));
    }

    candidates.sort_by(|(left_path, _), (right_path, _)| {
        file_priority(left_path).cmp(&file_priority(right_path))
    });
    let files: Vec<RepoFile> = candidates
        .into_iter()
        .take(limits.max_files)
        .map(|(_, file)| file)
        .collect();
    Ok(ExtractedArchive {
        files,
        entries_seen,
        skipped,
    })
}

/// Lower is scanned first: API and client code, then types, then app source, then the rest.
fn file_priority(path: &str) -> (u8, usize, String) {
    let lower = path.to_ascii_lowercase();
    let score = if ["api", "client", "service", "fetch", "http", "request"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        0
    } else if ["type", "model", "interface", "schema"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        1
    } else if lower.starts_with("src/") || lower.starts_with("app/") || lower.starts_with("lib/") {
        2
    } else {
        3
    };
    (score, lower.matches('/').count(), path.to_owned())
}
