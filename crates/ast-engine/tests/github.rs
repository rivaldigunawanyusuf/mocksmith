use std::io::Write;

use ast_engine::{
    FetchError, RepoLimits, extract_tarball, parse_github_url, tarball_url, validate_host,
};
use flate2::Compression;
use flate2::write::GzEncoder;
use url::Url;

enum Entry<'a> {
    File(&'a str, &'a [u8]),
    Symlink(&'a str, &'a str),
}

fn build_tar_gz(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for entry in entries {
        let mut header = tar::Header::new_gnu();
        match entry {
            Entry::File(path, data) => {
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_entry_type(tar::EntryType::Regular);
                builder
                    .append_data(&mut header, path, *data)
                    .expect("append file");
            }
            Entry::Symlink(path, target) => {
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name(target).expect("link name");
                builder
                    .append_data(&mut header, path, std::io::empty())
                    .expect("append symlink");
            }
        }
    }
    let tar_bytes = builder.into_inner().expect("finish tar");
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&tar_bytes).expect("gzip write");
    encoder.finish().expect("gzip finish")
}

#[test]
fn parses_github_urls_strictly() {
    let parsed = parse_github_url("https://github.com/acme/shop").expect("valid");
    assert_eq!(parsed.owner, "acme");
    assert_eq!(parsed.repo, "shop");
    assert_eq!(parsed.git_ref, None);

    let parsed = parse_github_url("https://github.com/acme/shop.git").expect("dot git suffix");
    assert_eq!(parsed.repo, "shop");

    let parsed = parse_github_url("https://github.com/acme/shop/tree/feature/login").expect("ref");
    assert_eq!(parsed.git_ref.as_deref(), Some("feature/login"));

    for invalid in [
        "http://github.com/acme/shop",
        "https://gitlab.com/acme/shop",
        "git@github.com:acme/shop.git",
        "https://user:pass@github.com/acme/shop",
        "https://github.com:8443/acme/shop",
        "https://github.com/acme",
        "https://github.com/-bad/shop",
        "https://github.com/acme/..",
        "https://github.com/acme/bad repo",
        "https://github.com/acme/shop/blob/main/README.md",
        "https://github.com/acme/shop/tree/../../etc",
        "not a url",
    ] {
        assert!(
            matches!(parse_github_url(invalid), Err(FetchError::InvalidUrl(_))),
            "expected rejection for {invalid}"
        );
    }
}

#[test]
fn builds_tarball_url_on_the_api_host() {
    let parsed = parse_github_url("https://github.com/acme/shop").expect("valid");
    let url = tarball_url(&parsed).expect("url");
    assert_eq!(
        url.as_str(),
        "https://api.github.com/repos/acme/shop/tarball"
    );

    let parsed =
        parse_github_url("https://github.com/acme/shop/tree/feature/login").expect("valid");
    let url = tarball_url(&parsed).expect("url");
    assert_eq!(
        url.as_str(),
        "https://api.github.com/repos/acme/shop/tarball/feature/login"
    );
}

#[test]
fn host_allowlist_accepts_only_github_infrastructure() {
    for allowed in [
        "https://api.github.com/repos/a/b/tarball",
        "https://codeload.github.com/a/b/tar.gz/main",
        "https://raw.githubusercontent.com/a/b/main/file.ts",
    ] {
        assert!(
            validate_host(&Url::parse(allowed).expect("url")).is_ok(),
            "{allowed}"
        );
    }
    for blocked in [
        "http://api.github.com/repos/a/b",
        "https://evil.example.com/a/b",
        "https://169.254.169.254/latest/meta-data",
        "https://api.github.com.evil.example/repos/a/b",
        "https://user@api.github.com/repos/a/b",
        "https://api.github.com:8443/repos/a/b",
    ] {
        assert!(
            matches!(
                validate_host(&Url::parse(blocked).expect("url")),
                Err(FetchError::DisallowedHost(_))
            ),
            "{blocked}"
        );
    }
}

#[test]
fn extracts_only_allowed_files_in_priority_order() {
    let archive = build_tar_gz(&[
        Entry::File("acme-shop-abc123/README.md", b"# shop"),
        Entry::File(
            "acme-shop-abc123/src/Widget.svelte",
            b"<script>fetch('/widgets')</script>",
        ),
        Entry::File(
            "acme-shop-abc123/src/types.ts",
            b"export interface Item { id: number }",
        ),
        Entry::File("acme-shop-abc123/src/api/client.ts", b"fetch('/api/items')"),
        Entry::File(
            "acme-shop-abc123/node_modules/pkg/index.js",
            b"fetch('/ignored')",
        ),
        Entry::File("acme-shop-abc123/dist/bundle.js", b"fetch('/ignored')"),
        Entry::File("acme-shop-abc123/.env", b"SECRET=1"),
        Entry::File("acme-shop-abc123/.env.example", b"SECRET="),
        Entry::File("acme-shop-abc123/certs/server.pem", b"-----BEGIN"),
        Entry::File("acme-shop-abc123/keys/private.key", b"key"),
        Entry::Symlink("acme-shop-abc123/src/link.ts", "/etc/passwd"),
    ]);
    let result = extract_tarball(&archive, &RepoLimits::default()).expect("extract");
    let paths: Vec<&str> = result.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        vec!["src/api/client.ts", "src/types.ts", "src/Widget.svelte"]
    );
    assert_eq!(result.entries_seen, 11);
    assert!(result.skipped >= 8);
    assert!(result.files.iter().all(|file| !file.path.contains(".env")));
}

#[test]
fn caps_file_count_and_file_size() {
    let archive = build_tar_gz(&[
        Entry::File("repo-main/a/api.ts", b"fetch('/a')"),
        Entry::File("repo-main/b/api.ts", b"fetch('/b')"),
        Entry::File("repo-main/c/api.ts", b"fetch('/c')"),
        Entry::File("repo-main/big/types.ts", &[b'x'; 200]),
    ]);
    let limits = RepoLimits {
        max_files: 2,
        max_file_bytes: 100,
        ..RepoLimits::default()
    };
    let result = extract_tarball(&archive, &limits).expect("extract");
    assert_eq!(result.files.len(), 2);
    assert!(result.files.iter().all(|file| file.path != "big/types.ts"));
}

#[test]
fn enforces_entry_and_size_caps() {
    let archive = build_tar_gz(&[
        Entry::File("repo-main/a.ts", b"fetch('/a')"),
        Entry::File("repo-main/b.ts", b"fetch('/b')"),
        Entry::File("repo-main/c.ts", b"fetch('/c')"),
    ]);
    let too_many = RepoLimits {
        max_entries: 2,
        ..RepoLimits::default()
    };
    assert!(matches!(
        extract_tarball(&archive, &too_many),
        Err(FetchError::TooManyEntries)
    ));
    let too_large = RepoLimits {
        max_total_bytes: 5,
        ..RepoLimits::default()
    };
    assert!(matches!(
        extract_tarball(&archive, &too_large),
        Err(FetchError::UncompressedTooLarge)
    ));
    assert!(matches!(
        extract_tarball(b"not a gzip archive", &RepoLimits::default()),
        Err(FetchError::Archive(_))
    ));
}
