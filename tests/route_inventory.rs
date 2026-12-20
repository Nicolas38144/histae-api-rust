use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Route {
    method: String,
    path: String,
}

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn documented_http_inventory_matches_rust_route_registrations() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let documented = documented_routes(&root.join("docs/api/http-contract.md"))?;
    let registered = registered_routes(&root.join("src"))?;
    let openapi: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("docs/api/openapi.json"))?)?;
    let mut machine_routes = BTreeSet::new();
    for (path, methods) in openapi["paths"]
        .as_object()
        .ok_or("missing OpenAPI paths")?
    {
        let path = normalize_axum_path(path);
        for method in methods
            .as_object()
            .ok_or("invalid OpenAPI operation")?
            .keys()
        {
            machine_routes.insert(Route {
                method: method.to_uppercase(),
                path: path.clone(),
            });
        }
    }
    assert_eq!(documented, machine_routes, "OpenAPI route inventory");

    let missing = documented
        .difference(&registered)
        .cloned()
        .collect::<Vec<_>>();
    let undocumented = registered
        .difference(&documented)
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty() && undocumented.is_empty(),
        "HTTP inventory differs: missing in Rust={missing:#?}; undocumented in Rust={undocumented:#?}"
    );
    assert_eq!(
        documented.len(),
        166,
        "review the expected route count when the contract changes"
    );
    Ok(())
}

#[test]
fn admin_matrix_covers_all_routes_including_the_match_alias() -> TestResult {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/api");
    let admin = documented_routes(&docs.join("http-contract.md"))?
        .into_iter()
        .filter(|r| r.path.starts_with("/api/admin/") || r.path == "/api/matches/:userId")
        .collect::<BTreeSet<_>>();
    assert_eq!(
        documented_routes(&docs.join("admin-permissions.md"))?,
        admin
    );
    Ok(())
}

#[test]
fn postman_collections_cover_the_same_routes_and_keep_admin_cookie_authentication() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let documented = documented_routes(&root.join("docs/api/http-contract.md"))?;
    let expected: BTreeSet<_> = documented
        .into_iter()
        .map(|route| Route {
            path: normalized_parameters(&route.path),
            ..route
        })
        .collect();
    for language in ["fr", "en"] {
        let source =
            fs::read_to_string(root.join(format!("postman/postman_collection_{language}.json")))?;
        let collection: serde_json::Value = serde_json::from_str(&source)?;
        let mut routes = Vec::new();
        collect_postman_routes(&collection["item"], &mut routes)?;
        assert_eq!(
            routes.len(),
            expected.len(),
            "Postman request count: {language}"
        );
        assert_eq!(
            routes.into_iter().collect::<BTreeSet<_>>(),
            expected,
            "Postman routes: {language}"
        );
    }
    Ok(())
}

fn collect_postman_routes(
    items: &serde_json::Value,
    routes: &mut Vec<Route>,
) -> Result<(), &'static str> {
    for item in items.as_array().ok_or("expected a Postman items array")? {
        if let Some(children) = item.get("item") {
            collect_postman_routes(children, routes)?;
            continue;
        }
        let request = &item["request"];
        let url = request["url"]
            .as_str()
            .or_else(|| request["url"]["raw"].as_str())
            .ok_or("missing Postman URL")?;
        let relative_url = url
            .strip_prefix("{{baseUrl}}")
            .ok_or("Postman URL must use the configurable API origin")?;
        let path = relative_url
            .split_once('?')
            .map_or(relative_url, |(path, _)| path);
        if (path.starts_with("/api/admin/")
            || normalized_parameters(path) == "/api/matches/:parameter"
                && request["method"] == "GET")
            && !path.contains("/auth/login/")
            && !path.contains("/auth/bootstrap/")
        {
            assert_eq!(
                request["auth"]["type"], "noauth",
                "admin must not inherit a mobile JWT: {path}"
            );
            assert!(
                request["header"]
                    .as_array()
                    .ok_or("missing Postman administrator headers")?
                    .iter()
                    .any(|header| {
                        header["key"]
                            .as_str()
                            .is_some_and(|key| key.eq_ignore_ascii_case("cookie"))
                            && header["value"] == "{{adminCookie}}"
                            && header["disabled"] != true
                    }),
                "administrator cookie is required: {path}"
            );
        }
        if path.starts_with("/api/web/") {
            assert_eq!(
                request["auth"]["type"], "noauth",
                "website requests must not inherit a mobile JWT: {path}"
            );
            let headers = request["header"]
                .as_array()
                .ok_or("missing Postman website headers")?;
            let has_header = |name: &str, value: &str| {
                headers.iter().any(|header| {
                    header["key"]
                        .as_str()
                        .is_some_and(|key| key.eq_ignore_ascii_case(name))
                        && header["value"] == value
                        && header["disabled"] != true
                })
            };
            if request["method"] != "GET" {
                assert!(
                    has_header("Origin", "{{webAccountOrigin}}"),
                    "website mutation origin: {path}"
                );
            }
            if !path.contains("/otp/") && !path.ends_with("/plans") {
                assert!(
                    has_header("Cookie", "{{webAccountCookie}}"),
                    "website session cookie: {path}"
                );
            }
        }
        routes.push(Route {
            method: request["method"]
                .as_str()
                .ok_or("missing Postman request method")?
                .to_owned(),
            path: normalized_parameters(path),
        });
    }
    Ok(())
}

fn normalized_parameters(path: &str) -> String {
    path.split('/')
        .map(|part| {
            if part.starts_with(':') || part.starts_with("{{") {
                ":parameter"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn documented_routes(path: &Path) -> std::io::Result<BTreeSet<Route>> {
    let source = fs::read_to_string(path)?;
    Ok(source
        .lines()
        .filter_map(|line| {
            let mut cells = line.split('|').map(str::trim);
            let _empty = cells.next()?;
            let method = cells.next()?;
            let path = cells.next()?.strip_prefix('`')?.strip_suffix('`')?;
            is_method(method).then(|| Route {
                method: method.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect())
}

fn registered_routes(root: &Path) -> std::io::Result<BTreeSet<Route>> {
    let mut files = Vec::new();
    collect_rust_files(root, &mut files)?;
    let sources: Vec<_> = files
        .into_iter()
        .map(fs::read_to_string)
        .collect::<std::io::Result<_>>()?;
    let constants: BTreeMap<_, _> = sources
        .iter()
        .flat_map(|source| source.lines())
        .filter_map(route_path_constant)
        .collect();
    let mut routes = BTreeSet::new();
    for source in &sources {
        for (argument, handlers) in route_calls(source) {
            let Some(path) = string_literal(argument).or_else(|| constants.get(argument).copied())
            else {
                continue;
            };
            if !(path.starts_with("/api/") || path.starts_with("/health/")) {
                continue;
            }
            let normalized = normalize_axum_path(path);
            for (method, function) in [
                ("GET", "get"),
                ("POST", "post"),
                ("PUT", "put"),
                ("PATCH", "patch"),
                ("DELETE", "delete"),
            ] {
                if contains_call(handlers, function) {
                    routes.insert(Route {
                        method: method.to_owned(),
                        path: normalized.clone(),
                    });
                }
            }
        }
    }
    Ok(routes)
}

fn route_path_constant(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let declaration = line
        .strip_prefix("pub(crate) ")
        .unwrap_or(line)
        .strip_prefix("const ")?;
    let (name, value) = declaration.split_once(':')?;
    let literal = value
        .trim()
        .strip_prefix("&str")?
        .trim_start()
        .strip_prefix('=')?
        .trim()
        .strip_suffix(';')?;
    let path = string_literal(literal)?;
    path.starts_with('/').then_some((name.trim(), path))
}

fn string_literal(value: &str) -> Option<&str> {
    value.strip_prefix('"')?.strip_suffix('"')
}

fn collect_rust_files(directory: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect_rust_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    Ok(())
}

fn route_calls(source: &str) -> Vec<(&str, &str)> {
    let mut calls = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = source[cursor..].find(".route(") {
        let start = cursor + offset + ".route(".len();
        let Some(end) = matching_parenthesis(source, start) else {
            break;
        };
        let arguments = &source[start..end];
        if let Some(comma) = top_level_comma(arguments) {
            calls.push((arguments[..comma].trim(), &arguments[comma + 1..]));
        }
        cursor = end + 1;
    }
    calls
}

fn matching_parenthesis(source: &str, start: usize) -> Option<usize> {
    let mut depth = 1_u32;
    let mut string = false;
    let mut escaped = false;
    for (offset, character) in source[start..].char_indices() {
        if string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                string = false;
            }
            continue;
        }
        match character {
            '"' => string = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn top_level_comma(arguments: &str) -> Option<usize> {
    let mut depth = 0_u32;
    let mut string = false;
    let mut escaped = false;
    for (offset, character) in arguments.char_indices() {
        if string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                string = false;
            }
            continue;
        }
        match character {
            '"' => string = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return Some(offset),
            _ => {}
        }
    }
    None
}

fn contains_call(source: &str, function: &str) -> bool {
    source.match_indices(function).any(|(index, _)| {
        let before = source[..index].chars().next_back();
        let after = source[index + function.len()..].trim_start().chars().next();
        !before.is_some_and(|value| value.is_ascii_alphanumeric() || value == '_')
            && after == Some('(')
    })
}

fn normalize_axum_path(path: &str) -> String {
    let mut normalized = String::with_capacity(path.len());
    let mut parameter = false;
    for character in path.chars() {
        match character {
            '{' => {
                parameter = true;
                normalized.push(':');
            }
            '}' => parameter = false,
            _ => normalized.push(character),
        }
    }
    debug_assert!(!parameter);
    normalized
}

fn is_method(value: &str) -> bool {
    matches!(value, "GET" | "POST" | "PUT" | "PATCH" | "DELETE")
}
