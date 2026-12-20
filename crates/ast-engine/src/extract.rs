//! Deterministic extraction of HTTP calls and TypeScript types using tree-sitter.

use std::collections::{BTreeMap, BTreeSet};

use core_types::{FieldType, HttpMethod};
use serde::{Deserialize, Serialize};
use tree_sitter::{Node, Parser};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedEndpoint {
    pub method: HttpMethod,
    pub path: String,
    pub raw_url: String,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedField {
    pub name: String,
    pub ty: FieldType,
    pub optional: bool,
    pub nullable: bool,
    pub enum_values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedType {
    pub name: String,
    pub fields: Vec<ExtractedField>,
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedCall {
    pub file: String,
    pub line: u32,
    pub reason: String,
    pub raw: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReport {
    pub endpoints: Vec<ExtractedEndpoint>,
    pub types: Vec<ExtractedType>,
    pub unresolved: Vec<UnresolvedCall>,
    pub files_scanned: usize,
}

impl ScanReport {
    pub fn verified_items(&self) -> usize {
        self.endpoints.len() + self.types.iter().map(|t| t.fields.len()).sum::<usize>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
}

fn language_for_extension(file: &str) -> Option<Language> {
    let lower = file.to_ascii_lowercase();
    let extension = lower.rsplit('.').next()?;
    match extension {
        "ts" | "mts" | "cts" => Some(Language::TypeScript),
        "tsx" => Some(Language::Tsx),
        "js" | "mjs" | "cjs" => Some(Language::JavaScript),
        "jsx" => Some(Language::Jsx),
        "svelte" | "vue" => None,
        _ => None,
    }
}

fn ts_language(language: Language) -> tree_sitter::Language {
    match language {
        Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Language::JavaScript | Language::Jsx => tree_sitter_javascript::LANGUAGE.into(),
    }
}

/// Scans one source file, choosing the grammar from the file extension.
pub fn scan_source(file: &str, source: &str) -> ScanReport {
    let lower = file.to_ascii_lowercase();
    if lower.ends_with(".svelte") || lower.ends_with(".vue") {
        return scan_component(file, source);
    }
    let Some(language) = language_for_extension(file) else {
        return ScanReport::default();
    };
    let mut report = scan_with_language(file, source, language, 0);
    report.files_scanned = 1;
    report
}

/// Scans many files, deduplicating endpoints by method and normalized path.
pub fn scan_files(files: &[(String, String)]) -> ScanReport {
    let mut combined = ScanReport::default();
    let mut seen_routes: BTreeSet<(HttpMethod, String)> = BTreeSet::new();
    let mut seen_types: BTreeSet<String> = BTreeSet::new();
    for (file, source) in files {
        let scan = scan_source(file, source);
        if scan.files_scanned == 0 {
            continue;
        }
        combined.files_scanned += 1;
        for endpoint in scan.endpoints {
            if seen_routes.insert((endpoint.method, endpoint.path.clone())) {
                combined.endpoints.push(endpoint);
            }
        }
        for extracted in scan.types {
            if seen_types.insert(extracted.name.clone()) {
                combined.types.push(extracted);
            }
        }
        combined.unresolved.extend(scan.unresolved);
    }
    combined
}

fn scan_component(file: &str, source: &str) -> ScanReport {
    let mut report = ScanReport::default();
    let mut found_script = false;
    let lower = source.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(start_rel) = lower[cursor..].find("<script") {
        let start = cursor + start_rel;
        let Some(tag_end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag_end = start + tag_end_rel;
        let tag = &lower[start..=tag_end];
        let is_ts = tag.contains("lang=\"ts\"")
            || tag.contains("lang='ts'")
            || tag.contains("lang=\"typescript\"")
            || tag.contains("lang='typescript'");
        let Some(close_rel) = lower[tag_end..].find("</script>") else {
            break;
        };
        let body_start = tag_end + 1;
        let body_end = tag_end + close_rel;
        let body = &source[body_start..body_end];
        let language = if is_ts {
            Language::TypeScript
        } else {
            Language::JavaScript
        };
        let lines_before = source[..body_start].matches('\n').count();
        let mut part = scan_with_language(file, body, language, lines_before);
        report.endpoints.append(&mut part.endpoints);
        report.types.append(&mut part.types);
        report.unresolved.append(&mut part.unresolved);
        found_script = true;
        cursor = body_end + "</script>".len();
    }
    if found_script {
        report.files_scanned = 1;
    }
    report
}

fn scan_with_language(
    file: &str,
    source: &str,
    language: Language,
    line_offset: usize,
) -> ScanReport {
    let mut report = ScanReport::default();
    let mut parser = Parser::new();
    if parser.set_language(&ts_language(language)).is_err() {
        return report;
    }
    let Some(tree) = parser.parse(source, None) else {
        return report;
    };
    let root = tree.root_node();

    // Pass 1: find axios.create({ baseURL }) bindings and env-based base URLs.
    let mut axios_bases: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut env_bases: BTreeSet<String> = BTreeSet::new();
    collect_axios_bases(root, source, &mut axios_bases);
    collect_env_bases(root, source, &mut env_bases);

    // Pass 2: collect calls and type declarations.
    let mut seen_routes: BTreeSet<(HttpMethod, String)> = BTreeSet::new();
    let mut seen_types: BTreeSet<String> = BTreeSet::new();
    collect_nodes(
        root,
        source,
        file,
        line_offset,
        &axios_bases,
        &env_bases,
        &mut report,
        &mut seen_routes,
        &mut seen_types,
    );
    report
}

fn line_of(node: Node<'_>, line_offset: usize) -> u32 {
    (node.start_position().row as u32) + 1 + line_offset as u32
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

fn collect_axios_bases(node: Node<'_>, source: &str, bases: &mut BTreeMap<String, Option<String>>) {
    if node.kind() == "variable_declarator"
        && let (Some(name_node), Some(value)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("value"),
        )
        && name_node.kind() == "identifier"
        && value.kind() == "call_expression"
        && is_axios_create(value, source)
    {
        let base = axios_create_base_url(value, source);
        bases.insert(node_text(name_node, source).to_owned(), base);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_axios_bases(child, source, bases);
    }
}

fn collect_env_bases(node: Node<'_>, source: &str, env_bases: &mut BTreeSet<String>) {
    if node.kind() == "variable_declarator"
        && let (Some(name_node), Some(value)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("value"),
        )
        && name_node.kind() == "identifier"
        && is_env_expression(value, source)
    {
        env_bases.insert(node_text(name_node, source).to_owned());
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_env_bases(child, source, env_bases);
    }
}

fn is_env_expression(node: Node<'_>, source: &str) -> bool {
    let text = node_text(node, source).trim();
    text.starts_with("import.meta.env") || text.starts_with("process.env")
}

fn is_env_base_expression(node: Node<'_>, source: &str, env_bases: &BTreeSet<String>) -> bool {
    match node.kind() {
        "identifier" => env_bases.contains(node_text(node, source)),
        "member_expression" => is_env_expression(node, source),
        "parenthesized_expression" => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor)
                .next()
                .is_some_and(|inner| is_env_base_expression(inner, source, env_bases))
        }
        _ => false,
    }
}

fn is_axios_create(call: Node<'_>, source: &str) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() != "member_expression" {
        return false;
    }
    let object = function
        .child_by_field_name("object")
        .map(|node| node_text(node, source))
        .unwrap_or("");
    let property = function
        .child_by_field_name("property")
        .map(|node| node_text(node, source))
        .unwrap_or("");
    object == "axios" && property == "create"
}

fn axios_create_base_url(call: Node<'_>, source: &str) -> Option<String> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = first_named_argument(arguments)?;
    if first.kind() != "object" {
        return None;
    }
    let value = object_property(first, source, "baseURL")?;
    string_literal_value(value, source)
}

#[allow(clippy::too_many_arguments)]
fn collect_nodes(
    node: Node<'_>,
    source: &str,
    file: &str,
    line_offset: usize,
    axios_bases: &BTreeMap<String, Option<String>>,
    env_bases: &BTreeSet<String>,
    report: &mut ScanReport,
    seen_routes: &mut BTreeSet<(HttpMethod, String)>,
    seen_types: &mut BTreeSet<String>,
) {
    match node.kind() {
        "call_expression" => {
            analyze_call(
                node,
                source,
                file,
                line_offset,
                axios_bases,
                env_bases,
                report,
                seen_routes,
            );
        }
        "interface_declaration" => {
            if let Some(extracted) = extract_interface(node, source, file, line_offset)
                && seen_types.insert(extracted.name.clone())
            {
                report.types.push(extracted);
            }
        }
        "type_alias_declaration" => {
            if let Some(extracted) = extract_type_alias(node, source, file, line_offset)
                && seen_types.insert(extracted.name.clone())
            {
                report.types.push(extracted);
            }
        }
        _ => {}
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_nodes(
            child,
            source,
            file,
            line_offset,
            axios_bases,
            env_bases,
            report,
            seen_routes,
            seen_types,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn analyze_call(
    call: Node<'_>,
    source: &str,
    file: &str,
    line_offset: usize,
    axios_bases: &BTreeMap<String, Option<String>>,
    env_bases: &BTreeSet<String>,
    report: &mut ScanReport,
    seen_routes: &mut BTreeSet<(HttpMethod, String)>,
) {
    let Some(function) = call.child_by_field_name("function") else {
        return;
    };
    let line = line_of(call, line_offset);
    let raw = node_text(call, source).to_owned();
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return;
    };

    let function_kind = function.kind();
    let function_text = node_text(function, source);

    // fetch(...) and window.fetch(...)
    if (function_kind == "identifier" && function_text == "fetch")
        || (function_kind == "member_expression"
            && function
                .child_by_field_name("property")
                .is_some_and(|property| node_text(property, source) == "fetch")
            && function
                .child_by_field_name("object")
                .is_some_and(|object| {
                    matches!(node_text(object, source), "window" | "globalThis" | "self")
                }))
    {
        let Some(first) = first_named_argument(arguments) else {
            return;
        };
        let method = match second_named_argument(arguments) {
            Some(init) if init.kind() == "object" => object_property(init, source, "method")
                .and_then(|value| string_literal_value(value, source))
                .and_then(|text| parse_method(&text))
                .unwrap_or(HttpMethod::Get),
            _ => HttpMethod::Get,
        };
        let raw_url = node_text(first, source).to_owned();
        match url_from_expression(first, source, None, env_bases) {
            Some(path) => push_endpoint(
                report,
                seen_routes,
                ExtractedEndpoint {
                    method,
                    path,
                    raw_url,
                    file: file.to_owned(),
                    line,
                },
            ),
            None => report.unresolved.push(UnresolvedCall {
                file: file.to_owned(),
                line,
                reason: "URL built at runtime".to_owned(),
                raw: raw.clone(),
            }),
        }
        return;
    }

    // axios(...) and axios.request(...)
    let (axios_style, base): (Option<Option<HttpMethod>>, Option<&str>) =
        if function_kind == "identifier" && function_text == "axios" {
            (Some(None), None)
        } else if function_kind == "member_expression" {
            let object = function
                .child_by_field_name("object")
                .map(|node| node_text(node, source))
                .unwrap_or("");
            let property = function
                .child_by_field_name("property")
                .map(|node| node_text(node, source))
                .unwrap_or("");
            if object == "axios" {
                match property {
                    "request" => (Some(None), None),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options" => {
                        (Some(parse_method(property)), None)
                    }
                    _ => return,
                }
            } else if let Some(known_base) = axios_bases.get(object) {
                match property {
                    "request" => (Some(None), known_base.as_deref()),
                    "get" | "post" | "put" | "patch" | "delete" | "head" | "options" => {
                        (Some(parse_method(property)), known_base.as_deref())
                    }
                    _ => return,
                }
            } else {
                return;
            }
        } else {
            return;
        };

    let Some(method_hint) = axios_style else {
        return;
    };

    let (method, url_node, base_for_url): (HttpMethod, Node<'_>, Option<String>) =
        if let Some(method) = method_hint {
            let Some(first) = first_named_argument(arguments) else {
                return;
            };
            (method, first, base.map(str::to_owned))
        } else {
            // axios({ url, method }) or axios.request({ url, method })
            let Some(first) = first_named_argument(arguments) else {
                return;
            };
            if first.kind() != "object" {
                report.unresolved.push(UnresolvedCall {
                    file: file.to_owned(),
                    line,
                    reason: "request config is not an object literal".to_owned(),
                    raw,
                });
                return;
            }
            let Some(url_node) = object_property(first, source, "url") else {
                report.unresolved.push(UnresolvedCall {
                    file: file.to_owned(),
                    line,
                    reason: "request config has no url property".to_owned(),
                    raw,
                });
                return;
            };
            let method = object_property(first, source, "method")
                .and_then(|value| string_literal_value(value, source))
                .and_then(|text| parse_method(&text))
                .unwrap_or(HttpMethod::Get);
            let base_url = object_property(first, source, "baseURL")
                .and_then(|value| string_literal_value(value, source));
            (
                method,
                url_node,
                base_url.or_else(|| base.map(str::to_owned)),
            )
        };

    let raw_url = node_text(url_node, source).to_owned();
    match url_from_expression(url_node, source, base_for_url.as_deref(), env_bases) {
        Some(path) => push_endpoint(
            report,
            seen_routes,
            ExtractedEndpoint {
                method,
                path,
                raw_url,
                file: file.to_owned(),
                line,
            },
        ),
        None => report.unresolved.push(UnresolvedCall {
            file: file.to_owned(),
            line,
            reason: "URL built at runtime".to_owned(),
            raw,
        }),
    }
}

fn push_endpoint(
    report: &mut ScanReport,
    seen_routes: &mut BTreeSet<(HttpMethod, String)>,
    endpoint: ExtractedEndpoint,
) {
    if seen_routes.insert((endpoint.method, endpoint.path.clone())) {
        report.endpoints.push(endpoint);
    }
}

fn parse_method(text: &str) -> Option<HttpMethod> {
    match text.trim().to_ascii_uppercase().as_str() {
        "GET" => Some(HttpMethod::Get),
        "POST" => Some(HttpMethod::Post),
        "PUT" => Some(HttpMethod::Put),
        "PATCH" => Some(HttpMethod::Patch),
        "DELETE" => Some(HttpMethod::Delete),
        _ => None,
    }
}

fn first_named_argument(arguments: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = arguments.walk();
    arguments.named_children(&mut cursor).next()
}

fn second_named_argument(arguments: Node<'_>) -> Option<Node<'_>> {
    let mut cursor = arguments.walk();
    arguments.named_children(&mut cursor).nth(1)
}

fn object_property<'a>(object: Node<'a>, source: &str, key: &str) -> Option<Node<'a>> {
    let mut cursor = object.walk();
    for child in object.named_children(&mut cursor) {
        if child.kind() != "pair" {
            continue;
        }
        let Some(key_node) = child.child_by_field_name("key") else {
            continue;
        };
        let key_text = node_text(key_node, source);
        let key_text = key_text.trim_matches(|c| c == '"' || c == '\'' || c == '`');
        if key_text == key {
            return child.child_by_field_name("value");
        }
    }
    None
}

fn string_literal_value(node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() != "string" {
        return None;
    }
    unquote(node_text(node, source))
}

fn unquote(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if quote != b'\'' && quote != b'"' && quote != b'`' {
        return None;
    }
    if bytes[bytes.len() - 1] != quote {
        return None;
    }
    let inner = &text[1..text.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Resolves a URL expression into a normalized path template, or `None` when dynamic.
fn url_from_expression(
    node: Node<'_>,
    source: &str,
    base: Option<&str>,
    env_bases: &BTreeSet<String>,
) -> Option<String> {
    match node.kind() {
        "string" => {
            let value = unquote(node_text(node, source))?;
            if value.contains('?') && value.starts_with("http") {
                // Query strings on absolute URLs are still resolvable.
                return Some(normalize_path(base, &value));
            }
            Some(normalize_path(base, &value))
        }
        "template_string" => template_string_path(node, source, base, env_bases),
        "binary_expression" => {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            let operator = node
                .child_by_field_name("operator")
                .map(|op| node_text(op, source))
                .unwrap_or("");
            if operator != "+" {
                return None;
            }
            if is_env_base_expression(left, source, env_bases)
                && let Some(path) = url_from_expression(right, source, None, env_bases)
            {
                return Some(path);
            }
            let left_text = url_from_expression(left, source, base, env_bases)?;
            let right_name = if right.kind() == "identifier" {
                node_text(right, source)
            } else if right.kind() == "member_expression" {
                right
                    .child_by_field_name("property")
                    .map(|property| node_text(property, source))?
            } else {
                return None;
            };
            Some(normalize_path(
                None,
                &format!("{left_text}/{{{right_name}}}"),
            ))
        }
        "parenthesized_expression" => {
            let mut cursor = node.walk();
            let inner = node.named_children(&mut cursor).next()?;
            url_from_expression(inner, source, base, env_bases)
        }
        _ => None,
    }
}

fn template_string_path(
    node: Node<'_>,
    source: &str,
    base: Option<&str>,
    env_bases: &BTreeSet<String>,
) -> Option<String> {
    let mut cursor = node.walk();
    let mut out = String::new();
    let mut dynamic = false;
    let mut first_substitution = true;
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "string_fragment" | "escape_sequence" => {
                first_substitution = false;
                out.push_str(node_text(child, source));
            }
            "template_substitution" => {
                let mut inner_cursor = child.walk();
                let expression = child.named_children(&mut inner_cursor).next()?;
                let is_first = first_substitution;
                first_substitution = false;
                // A leading env-based base URL is removed from the path template.
                if is_first && is_env_base_expression(expression, source, env_bases) {
                    continue;
                }
                let name = if expression.kind() == "identifier" {
                    node_text(expression, source).to_owned()
                } else if expression.kind() == "member_expression" {
                    expression
                        .child_by_field_name("property")
                        .map(|property| node_text(property, source).to_owned())?
                } else {
                    return None;
                };
                dynamic = true;
                out.push('{');
                out.push_str(&name);
                out.push('}');
            }
            _ => {}
        }
    }
    if !dynamic && out.is_empty() {
        return None;
    }
    Some(normalize_path(base, &out))
}

fn normalize_path(base: Option<&str>, raw: &str) -> String {
    let trimmed = raw.trim();
    let mut path = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        url::Url::parse(trimmed)
            .map(|parsed| parsed.path().to_owned())
            .unwrap_or_else(|_| trimmed.to_owned())
    } else if let Some(base) = base {
        // axios baseURL is prepended even when the request path starts with a slash.
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            trimmed.trim_start_matches('/')
        )
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    };
    if let Some(index) = path.find(['?', '#']) {
        path.truncate(index);
    }
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    let trimmed_end = path.trim_end_matches('/');
    if trimmed_end.is_empty() {
        "/".to_owned()
    } else {
        trimmed_end.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Type extraction
// ---------------------------------------------------------------------------

fn extract_interface(
    node: Node<'_>,
    source: &str,
    file: &str,
    line_offset: usize,
) -> Option<ExtractedType> {
    let name = node
        .child_by_field_name("name")
        .map(|name| node_text(name, source).to_owned())?;
    let body =
        find_child_kind(node, "interface_body").or_else(|| find_child_kind(node, "object_type"))?;
    let fields = extract_object_fields(body, source);
    if fields.is_empty() {
        return None;
    }
    Some(ExtractedType {
        name,
        fields,
        file: file.to_owned(),
        line: line_of(node, line_offset),
    })
}

fn extract_type_alias(
    node: Node<'_>,
    source: &str,
    file: &str,
    line_offset: usize,
) -> Option<ExtractedType> {
    let name = node
        .child_by_field_name("name")
        .map(|name| node_text(name, source).to_owned())?;
    let value = node.child_by_field_name("value")?;
    if value.kind() != "object_type" {
        return None;
    }
    let fields = extract_object_fields(value, source);
    if fields.is_empty() {
        return None;
    }
    Some(ExtractedType {
        name,
        fields,
        file: file.to_owned(),
        line: line_of(node, line_offset),
    })
}

fn find_child_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == kind)
}

fn extract_object_fields(body: Node<'_>, source: &str) -> Vec<ExtractedField> {
    let mut fields = Vec::new();
    let mut cursor = body.walk();
    for child in body.named_children(&mut cursor) {
        if child.kind() != "property_signature" {
            continue;
        }
        let Some(name_node) = child.child_by_field_name("name") else {
            continue;
        };
        let name = node_text(name_node, source)
            .trim_matches(|c| c == '"' || c == '\'' || c == '`')
            .to_owned();
        if name.is_empty() {
            continue;
        }
        let optional = has_optional_marker(child, name_node, source);
        let type_node = child.child_by_field_name("type");
        let parsed = type_node
            .and_then(|node| parse_type_node(node, source))
            .unwrap_or(ParsedType {
                ty: FieldType::Json,
                nullable: false,
                enum_values: Vec::new(),
            });
        let (ty, enum_values) = refine_string_type(&name, parsed.ty, parsed.enum_values);
        fields.push(ExtractedField {
            name,
            ty,
            optional,
            nullable: parsed.nullable,
            enum_values,
        });
    }
    fields
}

fn has_optional_marker(property: Node<'_>, name_node: Node<'_>, source: &str) -> bool {
    let mut cursor = property.walk();
    for child in property.children(&mut cursor) {
        if child.kind() == "?" {
            return true;
        }
    }
    let start = name_node.end_byte();
    let end = property.end_byte().min(start + 3);
    source
        .get(start..end)
        .is_some_and(|text| text.trim_start().starts_with('?'))
}

fn refine_string_type(
    name: &str,
    ty: FieldType,
    enum_values: Vec<String>,
) -> (FieldType, Vec<String>) {
    if ty != FieldType::String {
        return (ty, enum_values);
    }
    let lower = name.to_ascii_lowercase();
    if lower == "email" || lower.ends_with("_email") || lower.ends_with("email") {
        return (FieldType::Email, enum_values);
    }
    if lower == "url" || lower == "website" || lower.ends_with("_url") || lower.ends_with("url") {
        return (FieldType::Url, enum_values);
    }
    (ty, enum_values)
}

#[derive(Debug, Clone)]
struct ParsedType {
    ty: FieldType,
    nullable: bool,
    enum_values: Vec<String>,
}

fn flatten_union<'a>(node: Node<'a>, out: &mut Vec<Node<'a>>) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "union_type" {
            flatten_union(child, out);
        } else {
            out.push(child);
        }
    }
}

fn parse_type_node(node: Node<'_>, source: &str) -> Option<ParsedType> {
    match node.kind() {
        "type_annotation" => {
            let mut cursor = node.walk();
            let inner = node.named_children(&mut cursor).next()?;
            parse_type_node(inner, source)
        }
        "predefined_type" => {
            let parsed = match node_text(node, source) {
                "string" => ParsedType {
                    ty: FieldType::String,
                    nullable: false,
                    enum_values: Vec::new(),
                },
                "number" => ParsedType {
                    ty: FieldType::Number,
                    nullable: false,
                    enum_values: Vec::new(),
                },
                "boolean" => ParsedType {
                    ty: FieldType::Boolean,
                    nullable: false,
                    enum_values: Vec::new(),
                },
                _ => ParsedType {
                    ty: FieldType::Json,
                    nullable: false,
                    enum_values: Vec::new(),
                },
            };
            Some(parsed)
        }
        "type_identifier" => {
            let ty = match node_text(node, source) {
                "Date" => FieldType::Datetime,
                "string" | "String" => FieldType::String,
                _ => FieldType::Json,
            };
            Some(ParsedType {
                ty,
                nullable: false,
                enum_values: Vec::new(),
            })
        }
        "literal_type" => {
            let mut cursor = node.walk();
            let inner = node.named_children(&mut cursor).next()?;
            match inner.kind() {
                "string" => {
                    let value = unquote(node_text(inner, source))?;
                    Some(ParsedType {
                        ty: FieldType::Enum,
                        nullable: false,
                        enum_values: vec![value],
                    })
                }
                "true" | "false" => Some(ParsedType {
                    ty: FieldType::Boolean,
                    nullable: false,
                    enum_values: Vec::new(),
                }),
                "number" => Some(ParsedType {
                    ty: FieldType::Number,
                    nullable: false,
                    enum_values: Vec::new(),
                }),
                _ => Some(ParsedType {
                    ty: FieldType::Json,
                    nullable: false,
                    enum_values: Vec::new(),
                }),
            }
        }
        "union_type" => {
            let mut flattened = Vec::new();
            flatten_union(node, &mut flattened);
            let mut nullable = false;
            let mut members: Vec<Node<'_>> = Vec::new();
            for child in flattened {
                let text = node_text(child, source);
                if text == "null" || text == "undefined" {
                    nullable = true;
                    continue;
                }
                members.push(child);
            }
            if members.len() == 1 {
                let mut parsed = parse_type_node(members[0], source)?;
                parsed.nullable |= nullable;
                return Some(parsed);
            }
            if !members.is_empty() && members.iter().all(|member| member.kind() == "literal_type") {
                let mut values = Vec::new();
                for member in members {
                    let mut inner_cursor = member.walk();
                    let inner = member.named_children(&mut inner_cursor).next()?;
                    if inner.kind() == "string" {
                        values.push(unquote(node_text(inner, source))?);
                    } else {
                        return Some(ParsedType {
                            ty: FieldType::Json,
                            nullable,
                            enum_values: Vec::new(),
                        });
                    }
                }
                return Some(ParsedType {
                    ty: FieldType::Enum,
                    nullable,
                    enum_values: values,
                });
            }
            Some(ParsedType {
                ty: FieldType::Json,
                nullable,
                enum_values: Vec::new(),
            })
        }
        "array_type" | "generic_type" | "object_type" | "tuple_type" | "function_type" => {
            Some(ParsedType {
                ty: FieldType::Json,
                nullable: false,
                enum_values: Vec::new(),
            })
        }
        _ => None,
    }
}
