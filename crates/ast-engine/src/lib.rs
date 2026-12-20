//! Deterministic importers that compile SQL, TypeScript, and repository inputs into blueprints.
//!
//! The tree-sitter scanner extracts HTTP calls and TypeScript type declarations from
//! TypeScript, JavaScript, TSX, JSX, Svelte, and Vue sources. The GitHub fetcher downloads
//! public repository tarballs through a fixed host allowlist and extracts them in memory.

pub mod extract;
pub mod github;
pub mod importers;

pub use extract::{
    ExtractedEndpoint, ExtractedField, ExtractedType, ScanReport, UnresolvedCall, scan_files,
    scan_source,
};
pub use github::{
    ALLOWED_HOSTS, ExtractedArchive, FetchError, FetchedRepo, ParsedRepoUrl, RepoFile, RepoLimits,
    extract_tarball, fetch_repo_files, parse_github_url, tarball_url, validate_host,
};
pub use importers::{ImportError, openapi, prisma, sql};
