use serde_json::Value;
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
    assert_eq!(
        documented_routes(&root.join("docs/api/route-checks.md"))?,
        documented,
        "the assembled router checks must cover the whole HTTP contract"
    );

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
        170,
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
    let permissions = documented_rows(&docs.join("admin-permissions.md"))?;
    let checks = documented_rows(&docs.join("route-checks.md"))?;
    assert_eq!(permissions.keys().cloned().collect::<BTreeSet<_>>(), admin);
    for (route, fields) in permissions {
        let recent = match fields[1].as_str() {
            "Oui" => " (récente)",
            "Non" => "",
            other => panic!("unknown recency value {other} for {route:?}"),
        };
        assert_eq!(
            checks[&route][0],
            format!("{}{recent}", fields[0]),
            "{route:?}"
        );
    }
    Ok(())
}

#[test]
fn postman_collections_match_the_http_inventory_and_each_other() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let expected: BTreeSet<_> = documented_routes(&root.join("docs/api/http-contract.md"))?
        .into_iter()
        .map(|route| Route {
            path: normalized_parameters(&route.path),
            ..route
        })
        .collect();
    let mut previous = None;
    for language in ["fr", "en"] {
        let source =
            fs::read_to_string(root.join(format!("postman/postman_collection_{language}.json")))?;
        let collection: Value = serde_json::from_str(&source)?;
        let variables = collection["variable"]
            .as_array()
            .ok_or("missing variables")?;
        let keys: BTreeSet<_> = variables.iter().filter_map(|v| v["key"].as_str()).collect();
        assert_eq!(
            keys.len(),
            variables.len(),
            "duplicate variable in {language}"
        );
        for part in source.split("{{").skip(1) {
            let (name, _) = part.split_once("}}").ok_or("unclosed Postman variable")?;
            assert!(
                name == "$guid" || keys.contains(name),
                "undeclared {name} in {language}"
            );
        }
        let mut routes = BTreeMap::new();
        collect_postman_routes(&collection["item"], &mut routes)?;
        assert_eq!(
            routes.keys().cloned().collect::<BTreeSet<_>>(),
            expected,
            "Postman routes: {language}"
        );
        if let Some(other) = previous {
            for (route, contract) in other {
                assert_eq!(
                    routes.get(&route),
                    Some(&contract),
                    "FR/EN differ for {route:?}"
                );
            }
        }
        previous = Some(routes);
    }
    Ok(())
}

fn collect_postman_routes(items: &Value, routes: &mut BTreeMap<Route, Value>) -> TestResult {
    for item in items.as_array().ok_or("expected a Postman items array")? {
        if let Some(children) = item.get("item") {
            collect_postman_routes(children, routes)?;
            continue;
        }
        let request = &item["request"];
        let url = &request["url"];
        let raw = url
            .as_str()
            .or_else(|| url["raw"].as_str())
            .ok_or("missing URL")?;
        let relative = raw.strip_prefix("{{baseUrl}}").ok_or("missing baseUrl")?;
        let (path, query) = relative.split_once('?').unwrap_or((relative, ""));
        if let Some(params) = url["query"].as_array() {
            let enabled = params
                .iter()
                .filter(|p| p["disabled"] != true)
                .map(|p| {
                    let key = p["key"].as_str().ok_or("missing parameter name")?;
                    let value = p["value"].as_str().ok_or("missing parameter value")?;
                    Ok::<_, &'static str>(format!("{key}={value}"))
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("&");
            assert_eq!(
                enabled, query,
                "Postman Params and raw URL differ for {path}"
            );
        }
        let route = Route {
            method: request["method"]
                .as_str()
                .ok_or("missing method")?
                .to_owned(),
            path: normalized_parameters(path),
        };
        let mut headers = BTreeMap::new();
        for h in request["header"].as_array().ok_or("missing headers")? {
            if h["disabled"] != true {
                let key = h["key"]
                    .as_str()
                    .ok_or("missing header name")?
                    .to_ascii_lowercase();
                let value = h["value"].as_str().ok_or("missing header value")?;
                assert!(
                    headers.insert(key, value).is_none(),
                    "duplicate header: {path}"
                );
            }
        }
        check_request_headers(request, &route, &headers);
        let body = postman_body(&request["body"], path)?;
        if path == "/api/auth/refresh" {
            assert_eq!(body["recovery_id"], "{{refreshRecoveryId}}");
            assert_eq!(headers["idempotency-key"], "{{refreshRecoveryId}}");
        }
        let contract = serde_json::json!([
            url,
            headers,
            request["auth"],
            body,
            item["event"],
            item["protocolProfileBehavior"]
        ]);
        assert!(
            routes.insert(route, contract).is_none(),
            "duplicate route: {path}"
        );
    }
    Ok(())
}

fn postman_body(body: &Value, path: &str) -> Result<Value, serde_json::Error> {
    let Some(raw) = body["raw"].as_str() else {
        return Ok(body.clone());
    };
    // These placeholders represent JSON numbers. Use distinct values for comparison.
    let json = raw
        .replace("{{continuationCreditCost}}", "0")
        .replace("{{moderationVersion}}", "2")
        .replace("{{smsSafetyVersion}}", "3")
        .replace("{{phonePolicyVersion}}", "4");
    let mut sample: Value = serde_json::from_str(&json)?;
    // Compare field names, enum values and references, ignoring localized example text.
    for field in [
        "message",
        "content",
        "bio",
        "name",
        "reason",
        "notes",
        "response",
        "description",
        "details",
    ] {
        if field == "reason" && path == "/api/reports" {
            continue;
        }
        if sample[field]
            .as_str()
            .is_some_and(|text| !text.starts_with("{{"))
        {
            sample[field] = Value::String(String::new());
        }
    }
    if let Some(answers) = sample["answers"].as_array_mut() {
        for entry in answers {
            assert!(entry["answer"].is_string());
            entry["answer"] = Value::String(String::new());
        }
    }
    Ok(sample)
}

fn check_request_headers(request: &Value, route: &Route, headers: &BTreeMap<String, &str>) {
    let path = route.path.as_str();
    let mutation = route.method != "GET";
    let header = |key: &str| headers.get(key).copied();
    let admin = path.starts_with("/api/admin/") || (!mutation && path == "/api/matches/:parameter");
    let web = path.starts_with("/api/web/");
    if admin && !path.contains("/auth/login/") && !path.contains("/auth/bootstrap/") {
        assert_eq!(header("cookie"), Some("{{adminCookie}}"), "{path}");
        if mutation {
            assert_eq!(header("origin"), Some("{{adminOrigin}}"), "{path}");
        }
    }
    if web {
        if mutation {
            assert_eq!(header("origin"), Some("{{webAccountOrigin}}"), "{path}");
        }
        if !path.contains("/otp/") {
            assert_eq!(header("cookie"), Some("{{webAccountCookie}}"), "{path}");
        }
    }
    let public = path.starts_with("/health/")
        || path.starts_with("/api/public/")
        || path.starts_with("/api/billing/")
        || path.starts_with("/api/auth/otp/")
        || path.ends_with("/webhook")
        || matches!(
            path,
            "/api/auth/refresh" | "/api/legal/documents" | "/api/plans"
        );
    if admin || web || public {
        assert_eq!(request["auth"]["type"], "noauth", "{path}");
    } else {
        assert_eq!(request["auth"]["type"], "bearer", "{path}");
        assert_eq!(
            request["auth"]["bearer"][0]["value"], "{{accessToken}}",
            "{path}"
        );
    }
    let json = request["body"]["mode"] == "raw";
    assert_eq!(
        header("content-type"),
        json.then_some("application/json"),
        "{path}"
    );
    if path == "/api/users/me/photo" && route.method == "PUT" {
        assert_eq!(request["body"]["formdata"][0]["key"], "photo");
        assert_eq!(request["body"]["formdata"][0]["type"], "file");
    }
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
    Ok(documented_rows(path)?.into_keys().collect())
}

fn documented_rows(path: &Path) -> std::io::Result<BTreeMap<Route, Vec<String>>> {
    let source = fs::read_to_string(path)?;
    let mut routes = BTreeMap::new();
    for line in source.lines() {
        let mut cells = line.split('|').skip(1).map(str::trim);
        let Some(method) = cells.next().filter(|method| is_method(method)) else {
            continue;
        };
        let Some(endpoint) = cells
            .next()
            .and_then(|v| v.strip_prefix('`')?.strip_suffix('`'))
        else {
            continue;
        };
        let route = Route {
            method: method.to_owned(),
            path: endpoint.to_owned(),
        };
        assert!(
            routes
                .insert(route, cells.map(str::to_owned).collect())
                .is_none(),
            "duplicate {method} {endpoint} in {}",
            path.display()
        );
    }
    Ok(routes)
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
                panic!("unresolved route path: {argument}");
            };
            if !(path.starts_with("/api/") || path.starts_with("/health/")) {
                continue;
            }
            let normalized = normalize_axum_path(path);
            let before = routes.len();
            for (method, function) in [
                ("GET", "get"),
                ("POST", "post"),
                ("PUT", "put"),
                ("PATCH", "patch"),
                ("DELETE", "delete"),
            ] {
                if contains_call(handlers, function) {
                    assert!(
                        routes.insert(Route {
                            method: method.to_owned(),
                            path: normalized.clone(),
                        }),
                        "duplicate {method} {normalized} in Rust"
                    );
                }
            }
            assert!(routes.len() > before, "unknown handler for {path}");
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
