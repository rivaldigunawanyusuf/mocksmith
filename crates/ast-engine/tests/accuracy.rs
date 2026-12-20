//! Labeled fixture accuracy benchmark for frontend endpoint extraction (precision and recall).

use std::collections::BTreeMap;

use ast_engine::scan_files;
use serde::Deserialize;

const FIXTURES: [(&str, &str); 6] = [
    (
        "storefront.ts",
        include_str!("fixtures/accuracy/storefront.ts"),
    ),
    (
        "checkout.tsx",
        include_str!("fixtures/accuracy/checkout.tsx"),
    ),
    ("cart.svelte", include_str!("fixtures/accuracy/cart.svelte")),
    ("profile.vue", include_str!("fixtures/accuracy/profile.vue")),
    ("legacy.js", include_str!("fixtures/accuracy/legacy.js")),
    (
        "env-process.ts",
        include_str!("fixtures/accuracy/env-process.ts"),
    ),
];

#[derive(Debug, Deserialize)]
struct Expected {
    calls: Vec<ExpectedCall>,
    unresolved: Vec<ExpectedUnresolved>,
}

#[derive(Debug, Deserialize)]
struct ExpectedCall {
    file: String,
    method: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct ExpectedUnresolved {
    file: String,
    count: usize,
}

/// Normalizes parameter names, trailing slashes, and method casing for matching.
fn normalize(method: &str, path: &str) -> String {
    let mut out = String::new();
    let mut in_param = false;
    for ch in path.chars() {
        match ch {
            '{' => {
                in_param = true;
                out.push('{');
            }
            '}' => {
                in_param = false;
                out.push('}');
            }
            _ if !in_param => out.push(ch),
            _ => {}
        }
    }
    let trimmed = out.trim_end_matches('/');
    let path = if trimmed.is_empty() {
        "/".to_owned()
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };
    format!("{} {path}", method.to_ascii_uppercase())
}

#[test]
fn ast_extraction_accuracy_on_labeled_fixtures() {
    let expected: Expected =
        serde_json::from_str(include_str!("fixtures/accuracy/expected.json")).expect("expected");
    let files: Vec<(String, String)> = FIXTURES
        .iter()
        .map(|(name, source)| ((*name).to_owned(), (*source).to_owned()))
        .collect();
    let report = scan_files(&files);

    let expected_keys: BTreeMap<String, usize> = expected
        .calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            (
                format!("{} {}", call.file, normalize(&call.method, &call.path)),
                index,
            )
        })
        .collect();
    let mut found_keys: BTreeMap<String, usize> = BTreeMap::new();
    for endpoint in &report.endpoints {
        let key = format!(
            "{} {}",
            endpoint.file,
            normalize(endpoint.method.as_str(), &endpoint.path)
        );
        *found_keys.entry(key).or_insert(0) += 1;
    }

    let mut true_positives = 0usize;
    let mut false_negatives: Vec<String> = Vec::new();
    for key in expected_keys.keys() {
        if found_keys.contains_key(key) {
            true_positives += 1;
        } else {
            false_negatives.push(key.clone());
        }
    }
    let mut false_positives: Vec<String> = Vec::new();
    for (key, count) in &found_keys {
        let expected_count = usize::from(expected_keys.contains_key(key));
        if *count > expected_count {
            false_positives.push(key.clone());
        }
    }
    let false_positive_count: usize = found_keys
        .iter()
        .map(|(key, count)| count.saturating_sub(usize::from(expected_keys.contains_key(key))))
        .sum();
    let precision = if true_positives + false_positive_count == 0 {
        1.0
    } else {
        true_positives as f64 / (true_positives + false_positive_count) as f64
    };
    let recall = if expected_keys.is_empty() {
        1.0
    } else {
        true_positives as f64 / expected_keys.len() as f64
    };

    // Unresolved reporting: runtime-built URLs must be reported, not guessed.
    let mut reported_unresolved: BTreeMap<&str, usize> = BTreeMap::new();
    for call in &report.unresolved {
        *reported_unresolved.entry(call.file.as_str()).or_insert(0) += 1;
    }
    let expected_unresolved_total: usize = expected.unresolved.iter().map(|item| item.count).sum();
    let mut matched_unresolved = 0usize;
    for item in &expected.unresolved {
        let found = reported_unresolved
            .get(item.file.as_str())
            .copied()
            .unwrap_or(0);
        matched_unresolved += found.min(item.count);
    }
    let unexpected_unresolved: usize = reported_unresolved
        .iter()
        .map(|(file, count)| {
            let expected_count = expected
                .unresolved
                .iter()
                .find(|item| item.file == *file)
                .map_or(0, |item| item.count);
            count.saturating_sub(expected_count)
        })
        .sum();
    let unresolved_recall = if expected_unresolved_total == 0 {
        1.0
    } else {
        matched_unresolved as f64 / expected_unresolved_total as f64
    };

    println!("AST extraction accuracy");
    println!("fixtures: {} files", FIXTURES.len());
    println!("expected call sites: {}", expected_keys.len());
    println!(
        "TP: {true_positives}  FP: {false_positive_count}  FN: {}",
        false_negatives.len()
    );
    println!("Precision: {precision:.4}");
    println!("Recall: {recall:.4}");
    println!(
        "Unresolved expected: {expected_unresolved_total}  reported: {}  matched: {matched_unresolved}  unexpected: {unexpected_unresolved}",
        report.unresolved.len()
    );
    println!("Unresolved recall: {unresolved_recall:.4}");
    for key in &false_positives {
        println!("FP: {key}");
    }
    for key in &false_negatives {
        println!("FN: {key}");
    }

    assert_eq!(precision, 1.0, "unexpected extracted endpoints");
    assert_eq!(recall, 1.0, "missed expected endpoints");
    assert_eq!(unresolved_recall, 1.0, "missed unresolved calls");
    assert_eq!(unexpected_unresolved, 0, "reported extra unresolved calls");
}
