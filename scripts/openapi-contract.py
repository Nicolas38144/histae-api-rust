"""Generate the private OpenAPI inventory and verify typed client contracts."""
import argparse
import datetime
import hashlib
import json
import uuid
from urllib.parse import urlparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "docs/api/openapi.json"
SCHEMAS = ROOT / "docs/api/openapi-models.json"
ROUTE = re.compile(r"^\| (GET|POST|PUT|PATCH|DELETE) \| \x60(/[^ \x60]+)\x60 \| (.*) \|$")
PARAM = re.compile(r":([A-Za-z][A-Za-z0-9_]*)")


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def ref(name):
    return {"$ref": f"#/components/schemas/{name}"}


def response(code, schema=None, mime="application/json"):
    result = {"description": {
        "200":"Success", "201":"Created", "202":"Accepted", "204":"No content",
        "400":"Invalid request", "401":"Authentication required", "403":"Forbidden",
        "404":"Not found", "409":"Conflict", "429":"Rate limit", "503":"Unavailable",
    }.get(code, "See HTTP contract")}
    if code in {"429", "503"}:
        result["headers"] = {"Retry-After": {"schema": {"type":"string"}, "description":"Honor the server delay when present."}}
    if code != "204":
        if schema is not None:
            result["content"] = {mime: {"schema": schema}}
        elif code.startswith(("4", "5")):
            result["content"] = {"application/json": {"schema": ref("Error")}}
    return result


def generate():
    model = load(SCHEMAS)
    admin = {}
    for line in (ROOT / "docs/api/admin-permissions.md").read_text(encoding="utf-8").splitlines():
        match = re.match(r"^\| (GET|POST|PATCH|DELETE|PUT) \| \x60([^ \x60]+)\x60 \| ([^|]+)\| ([^|]+)\|", line)
        if match:
            method, path, role, recent = match.groups()
            admin[(method, path)] = (role.strip(), recent.strip())
    paths = {}
    used_models = set()
    for line in (ROOT / "docs/api/http-contract.md").read_text(encoding="utf-8").splitlines():
        match = ROUTE.match(line)
        if not match:
            continue
        method, raw_path, description = match.groups()
        path = PARAM.sub(r"{\1}", raw_path)
        key = f"{method} {raw_path}"
        public_admin = "/admin/auth/login/" in path or "/admin/auth/bootstrap/" in path
        public = (public_admin or path.startswith(("/health/", "/api/auth/otp/", "/api/web/account/otp/"))
                  or path in {"/api/plans", "/api/legal/documents", "/api/auth/refresh", "/api/billing/store-products"}
                  or path.startswith("/api/public/") or path.endswith("/webhook"))
        security = [] if public else [{"adminCookie": []}] if (method, raw_path) in admin or path.startswith("/api/admin/") else [{"webCookie": []}] if path.startswith("/api/web/") else [{"bearer": []}]
        if path == "/api/billing/google-play/webhook":
            security = [{"googleOIDC": []}]
        elif path == "/api/auth/sweego/webhook":
            security = [{"sweegoSignature": []}]
        elif path == "/api/auth/admob/webhook":
            security = [{"admobSignature": []}]
        entry = {"description":description.replace("\\|","|").replace("\x60",""), "security":security,
                 "responses":{}, "x-schema-status":"typed"}
        if (method, raw_path) in admin:
            entry["x-admin-role"], entry["x-recent-authentication"] = admin[(method, raw_path)]
        params = [{"name":name, "in":"path", "required":True, "schema":{"type":"string"}} for name in PARAM.findall(raw_path)]
        for field in ("limit", "cursor"):
            if method == "GET" and re.search(r"\b" + field + r"\b", description):
                params.append({"name":field, "in":"query", "schema":{"type":"integer" if field=="limit" else "string"}})
        if params:
            entry["parameters"] = params
        assert key in model["operations"], f"Missing structured contract: {key}"
        used_models.add(key)
        spec = model["operations"][key]
        entry["responses"] = {
            code: response(code, ref(name) if name else None)
            for code, name in spec["responses"].items()
        }
        if "body" in spec:
            entry["requestBody"] = {"required":True,"content":{spec.get("body_mime","application/json"):{"schema":ref(spec["body"])}}}
        if spec.get("parameters"):
            existing = {(p["in"],p["name"]):p for p in entry.get("parameters", [])}
            for p in spec["parameters"]:
                existing[(p["in"],p["name"])] = p
            entry["parameters"] = list(existing.values())
        if spec.get("sse"):
            entry["responses"]["200"] = response("200", {"type":"string"}, "text/event-stream")
            entry["x-sse-events"] = {name: ref(schema) for name, schema in spec["sse_events"].items()}
        assert method.lower() not in paths.setdefault(path, {}), key
        paths[path][method.lower()] = entry
    assert used_models == set(model["operations"]), set(model["operations"]) - used_models
    return {"openapi":"3.1.0", "info":{"title":"Histae internal HTTP contract","version":model["version"],
             "description":"Private. Full route inventory; x-schema-status identifies typed operations. See http-contract.md for detailed rules, SSE and conditional authentication."},
            "paths":paths,"components":{"schemas":model["schemas"],"securitySchemes":{
                "bearer":{"type":"http","scheme":"bearer"},
                "googleOIDC":{"type":"http","scheme":"bearer","bearerFormat":"OIDC JWT"},
                "sweegoSignature":{"type":"apiKey","in":"header","name":"webhook-signature"},
                "admobSignature":{"type":"apiKey","in":"query","name":"signature"},
                "adminCookie":{"type":"apiKey","in":"cookie","name":"__Host-histae_admin_session"},
                "webCookie":{"type":"apiKey","in":"cookie","name":"__Host-histae_account"}}}}


def check_previous(old, current):
    """Conservative comparison: review removed/changed contracts and newly required inputs."""
    previous_version = old["info"]["version"]
    current_version = current["info"]["version"]
    if int(current_version.split(".")[0]) > int(previous_version.split(".")[0]):
        note = ROOT / f"docs/api/compatibility/{previous_version}-to-{current_version}.md"
        assert note.is_file() and note.stat().st_size > 0, "Breaking contract needs a versioned transition note"
        print(f"Explicit compatibility review required: {note.name}")
        return
    for path, methods in old["paths"].items():
        for method, operation in methods.items():
            new = current["paths"].get(path, {}).get(method)
            assert new is not None, f"removed operation {method} {path}"
            assert set(operation["responses"]) <= set(new["responses"]), f"removed response {method} {path}"
            for field in ("security", "requestBody", "x-admin-role", "x-recent-authentication"):
                assert operation.get(field) == new.get(field), f"changed {field} {method} {path}"
            for name, schema in operation.get("x-sse-events", {}).items():
                assert new.get("x-sse-events", {}).get(name) == schema, f"changed SSE event {name}"
            old_params = {(p["in"], p["name"]):p for p in operation.get("parameters", [])}
            new_params = {(p["in"], p["name"]):p for p in new.get("parameters", [])}
            for key, parameter in old_params.items():
                assert new_params.get(key) == parameter, f"changed parameter {method} {path} {key}"
            assert not any(p.get("required") and key not in old_params for key,p in new_params.items()), f"new required parameter {method} {path}"
            for code, value in operation["responses"].items():
                assert value.get("content") == new["responses"][code].get("content"), f"changed response {method} {path} {code}"
    for name, old_schema in old["components"]["schemas"].items():
        new_schema = current["components"]["schemas"].get(name)
        assert new_schema is not None, f"removed schema {name}"
        assert set(old_schema.get("properties", {})) <= set(new_schema.get("properties", {})), f"removed field {name}"
        assert new_schema.get("required", []) == old_schema.get("required", []), f"changed required fields {name}"
        for key, value in old_schema.get("properties", {}).items():
            assert new_schema["properties"].get(key) == value, f"changed field {name}.{key}"
        for key, value in old_schema.items():
            if key not in {"properties","required"}:
                assert new_schema.get(key) == value, f"changed schema {name}.{key}"


def validate_value(value, schema, schemas):
    if "$ref" in schema:
        validate_value(value, schemas[schema["$ref"].split("/")[-1]], schemas)
        return
    if "anyOf" in schema:
        for option in schema["anyOf"]:
            try:
                validate_value(value, option, schemas)
                return
            except AssertionError:
                continue
        raise AssertionError("No matching schema")
    kind = schema.get("type")
    types = {"object":dict, "array":list, "string":str, "boolean":bool,
             "integer":int, "null":type(None)}
    if kind in types:
        assert type(value) is types[kind], f"expected {kind}"
    if kind == "number":
        assert type(value) in (float,int)
    if "enum" in schema:
        assert value in schema["enum"]
    if "const" in schema:
        assert value == schema["const"]
    if kind == "string" and "format" in schema:
        try:
            if schema["format"] == "uuid":
                assert str(uuid.UUID(value)) == value
            elif schema["format"] == "date":
                assert datetime.date.fromisoformat(value).isoformat() == value
            elif schema["format"] == "date-time":
                assert datetime.datetime.fromisoformat(value.replace("Z","+00:00")).tzinfo is not None
            elif schema["format"] == "uri":
                assert urlparse(value).scheme
        except ValueError as error:
            raise AssertionError(f"invalid {schema['format']}") from error
    if "pattern" in schema:
        assert re.search(schema["pattern"],value)
    if kind == "object":
        assert set(schema.get("required", [])) <= value.keys()
        properties = schema.get("properties", {})
        if schema.get("additionalProperties") is False:
            assert value.keys() <= properties.keys()
        for key in value.keys() & properties.keys():
            validate_value(value[key],properties[key],schemas)
    if kind == "array":
        for element in value:
            validate_value(element,schema["items"],schemas)


def check_fixtures(contract):
    fixtures = load(ROOT/"tests/contract/shared-profiles.json")
    schemas = contract["components"]["schemas"]
    for key, name in {"profile":"Profile","consents":"ConsentState","admin_catalog":"AdminCatalog",
                      "admin_session":"AdminSession","bio_write":"BiographyWrite",
                      "first_sex_write":"InitialSexWrite","error":"Error"}.items():
        validate_value(fixtures[key],schemas[name],schemas)
    assert "content" not in contract["paths"]["/api/users/me/consents"]["put"]["responses"]["204"]



def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--against", type=Path)
    parser.add_argument("--workspace", type=Path, help="Four checked-out release repositories")
    args = parser.parse_args()
    contract = generate()
    check_fixtures(contract)
    if args.write:
        OUT.write_bytes((json.dumps(contract, ensure_ascii=False, indent=2) + "\n").encode())
    else:
        assert load(OUT) == contract, "OpenAPI drift; review and regenerate"
    if args.against and args.against.exists():
        check_previous(load(args.against), contract)
    if args.workspace:
        workspace = args.workspace
        manifest = load(workspace / "histae-site/docs/legal/editions/manifest.json")
        seed = load(ROOT / "db/012_legal_seed.json")
        assert len(seed) == len(manifest) == 6
        for document, entry in zip(seed, manifest, strict=True):
            for field in ("version", "slug", "consent_type"):
                assert document[field] == entry[field], f"{field}: legal seed metadata drift"
            hashes = {item["language"]: item["sha256"] for item in entry["translations"]}
            assert len(entry["translations"]) == 4
            texts = document["translations"]
            assert set(texts) == set(hashes) == {"fr", "en", "es", "it"}
            for language, markdown in texts.items():
                assert hashlib.sha256(markdown.encode()).hexdigest() == hashes[language], (
                    f"{entry['slug']}/{language}: legal seed text drift"
                )
        archive = [e for e in manifest if e["consent_type"]]
        assert len(archive) == 4, "Expected four consent documents"
        for client in ("histae-app","histae-dashboard"):
            assert load(workspace / client / "tests-contract.json") == load(ROOT / "tests/contract/shared-profiles.json"), f"{client}: contract fixtures drift"
        archive_sql = (ROOT / "db/011_legal_archive.sql").read_text(encoding="utf-8")
        for edition in archive:
            for t in edition["translations"]:
                row = [edition["consent_type"],edition["version"],t["language"],t["url"],t["sha256"]]
                pattern = r"\(\s*" + r"\s*,\s*".join(re.escape("'" + item + "'") for item in row) + r"\s*\)"
                assert re.search(pattern, archive_sql), "Missing exact archive migration row"
    typed = sum(op["x-schema-status"] == "typed" for methods in contract["paths"].values() for op in methods.values())
    print(f"OpenAPI: {sum(map(len, contract['paths'].values()))} operations, {typed} typed operations")


if __name__ == "__main__":
    main()
