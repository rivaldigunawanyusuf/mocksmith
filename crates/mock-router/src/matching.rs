//! Compiled route table: method and path matching with dynamic `{param}` segments.

use std::collections::HashMap;

use core_types::{Endpoint, HttpMethod, ProjectBlueprint};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Literal(String),
    Param(String),
}

#[derive(Debug, Clone)]
struct CompiledRoute {
    endpoint: Endpoint,
    segments: Vec<Segment>,
    method: HttpMethod,
}

#[derive(Debug, Clone)]
pub enum RouteMatch<'a> {
    Matched {
        endpoint: &'a Endpoint,
        params: HashMap<String, String>,
    },
    MethodNotAllowed {
        allowed: Vec<HttpMethod>,
    },
    NotFound {
        hint: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct CompiledRoutes {
    routes: Vec<CompiledRoute>,
}

impl CompiledRoutes {
    pub fn compile(blueprint: &ProjectBlueprint) -> Self {
        let routes = blueprint
            .endpoints
            .iter()
            .map(|endpoint| CompiledRoute {
                segments: compile_path(&endpoint.path),
                method: endpoint.method,
                endpoint: endpoint.clone(),
            })
            .collect();
        Self { routes }
    }

    pub fn match_route(&self, method: HttpMethod, path: &str) -> RouteMatch<'_> {
        let normalized = normalize_path(path);
        let request_segments = split_path(&normalized);
        let mut allowed: Vec<HttpMethod> = Vec::new();

        for route in &self.routes {
            if let Some(params) = match_segments(&route.segments, &request_segments) {
                if route.method == method {
                    return RouteMatch::Matched {
                        endpoint: &route.endpoint,
                        params,
                    };
                }
                if !allowed.contains(&route.method) {
                    allowed.push(route.method);
                }
            }
        }

        if !allowed.is_empty() {
            allowed.sort();
            return RouteMatch::MethodNotAllowed { allowed };
        }
        RouteMatch::NotFound {
            hint: self.closest_hint(&normalized),
        }
    }

    fn closest_hint(&self, path: &str) -> Option<String> {
        let mut best: Option<(usize, &CompiledRoute)> = None;
        for route in &self.routes {
            let distance = levenshtein(path, &route.endpoint.path);
            if best.is_none_or(|(current, _)| distance < current) {
                best = Some((distance, route));
            }
        }
        best.map(|(_, route)| format!("did you mean {} {}?", route.method, route.endpoint.path))
    }
}

/// Normalizes a request path: leading slash, no trailing slash except root.
pub fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else if trimmed.starts_with('/') {
        trimmed.to_owned()
    } else {
        format!("/{trimmed}")
    }
}

fn compile_path(path: &str) -> Vec<Segment> {
    split_path(path)
        .into_iter()
        .map(|segment| {
            if segment.starts_with('{') && segment.ends_with('}') && segment.len() > 2 {
                Segment::Param(segment[1..segment.len() - 1].to_owned())
            } else {
                Segment::Literal(segment.to_owned())
            }
        })
        .collect()
}

fn split_path(path: &str) -> Vec<&str> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('/').collect()
    }
}

fn match_segments(route: &[Segment], request: &[&str]) -> Option<HashMap<String, String>> {
    if route.len() != request.len() {
        return None;
    }
    let mut params = HashMap::new();
    for (expected, actual) in route.iter().zip(request) {
        match expected {
            Segment::Literal(literal) => {
                if literal != actual {
                    return None;
                }
            }
            Segment::Param(name) => {
                if actual.is_empty() {
                    return None;
                }
                params.insert(name.clone(), (*actual).to_owned());
            }
        }
    }
    Some(params)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b_chars.len()).collect();
    let mut current = vec![0usize; b_chars.len() + 1];
    for (i, a_char) in a_chars.iter().enumerate() {
        current[0] = i + 1;
        for (j, b_char) in b_chars.iter().enumerate() {
            let substitution = previous[j] + usize::from(a_char != b_char);
            current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b_chars.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_types::{Action, Provenance, ResponseShape};

    fn endpoint(id: &str, method: HttpMethod, path: &str) -> Endpoint {
        Endpoint {
            id: id.to_owned(),
            method,
            path: path.to_owned(),
            resource: None,
            action: Action::Custom,
            auth_required: false,
            summary: String::new(),
            response_shape: ResponseShape::Object,
            custom_response: None,
            provenance: Provenance::UserEdited,
            source_ref: None,
        }
    }

    fn routes() -> CompiledRoutes {
        CompiledRoutes {
            routes: vec![
                CompiledRoute {
                    endpoint: endpoint("orders.list", HttpMethod::Get, "/orders"),
                    segments: compile_path("/orders"),
                    method: HttpMethod::Get,
                },
                CompiledRoute {
                    endpoint: endpoint("orders.get", HttpMethod::Get, "/orders/{id}"),
                    segments: compile_path("/orders/{id}"),
                    method: HttpMethod::Get,
                },
                CompiledRoute {
                    endpoint: endpoint("orders.update", HttpMethod::Patch, "/orders/{id}"),
                    segments: compile_path("/orders/{id}"),
                    method: HttpMethod::Patch,
                },
                CompiledRoute {
                    endpoint: endpoint("orders.create", HttpMethod::Post, "/orders"),
                    segments: compile_path("/orders"),
                    method: HttpMethod::Post,
                },
            ],
        }
    }

    #[test]
    fn matches_literal_and_dynamic_paths() {
        let routes = routes();
        match routes.match_route(HttpMethod::Get, "/orders") {
            RouteMatch::Matched { endpoint, params } => {
                assert_eq!(endpoint.id, "orders.list");
                assert!(params.is_empty());
            }
            other => panic!("unexpected {other:?}"),
        }
        match routes.match_route(HttpMethod::Get, "/orders/42/") {
            RouteMatch::Matched { endpoint, params } => {
                assert_eq!(endpoint.id, "orders.get");
                assert_eq!(params.get("id").map(String::as_str), Some("42"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn reports_allowed_methods_for_a_known_path() {
        match routes().match_route(HttpMethod::Delete, "/orders/7") {
            RouteMatch::MethodNotAllowed { allowed } => {
                assert_eq!(allowed, vec![HttpMethod::Get, HttpMethod::Patch]);
            }
            other => panic!("unexpected {other:?}"),
        }
        match routes().match_route(HttpMethod::Put, "/orders") {
            RouteMatch::MethodNotAllowed { allowed } => {
                assert_eq!(allowed, vec![HttpMethod::Get, HttpMethod::Post]);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn unknown_paths_include_a_hint() {
        match routes().match_route(HttpMethod::Get, "/orderz") {
            RouteMatch::NotFound { hint } => {
                assert_eq!(hint.as_deref(), Some("did you mean GET /orders?"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(normalize_path("orders/"), "/orders");
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }
}
