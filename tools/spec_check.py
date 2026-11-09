#!/usr/bin/env python3
"""Checks the contracts in spec/ (milestones 5 and 6, scenarios API-01..03, API-10, API-12 and API-13).

agent-tools.json (model and SDK), reasons.json (every refusal) and api.openapi.json
(SDK and backend) must be well formed and consistent with each other and with
lg-core's rules. Every worked case in api.openapi.json must match its schemas; lg-api's
test api_11 then sends the same cases through the real routes. Rust tests in the crates
that emit reason codes check them against reasons.json (API-04, API-05).
Standard library only: a small validator covers the JSON Schema the spec uses.

Run from anywhere in the repo: python3 tools/spec_check.py
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = json.loads((ROOT / "spec" / "agent-tools.json").read_text(encoding="utf-8"))
REASONS = json.loads((ROOT / "spec" / "reasons.json").read_text(encoding="utf-8"))
API = json.loads((ROOT / "spec" / "api.openapi.json").read_text(encoding="utf-8"))

# The database's pattern for reason codes (decisions.reason, intents.drop_reason).
CODE_RE = re.compile(r"[a-z_]{1,64}")
# The most bytes a memo may take in the database (intents.memo).
MEMO_DB_BYTES = 1024


def tool(name: str) -> dict:
    return next(t for t in TOOLS["tools"] if t["name"] == name)


def api_01_the_model_sees_exactly_pay_and_payment_status_with_closed_inputs() -> None:
    assert [t["name"] for t in TOOLS["tools"]] == ["pay", "payment_status"]
    statuses = set(TOOLS["statuses"])
    assert statuses == {"pending", "settled", "refused", "failed", "unconfirmed"}
    for t in TOOLS["tools"]:
        for key in ("input_schema", "result_schema"):
            schema = t[key]
            assert schema["type"] == "object", (t["name"], key)
            assert schema["additionalProperties"] is False, (t["name"], key)
            assert set(schema["required"]) <= set(schema["properties"]), (t["name"], key)
        assert set(t["input_schema"]["required"]) == set(t["input_schema"]["properties"]), t["name"]
        result_statuses = set(t["result_schema"]["properties"]["status"]["enum"])
        assert result_statuses <= statuses, t["name"]
    # pay answers at once: it can't know yet that a payment settled or failed.
    assert set(tool("pay")["result_schema"]["properties"]["status"]["enum"]) == {
        "pending", "refused", "unconfirmed"}
    assert set(tool("payment_status")["result_schema"]["properties"]["status"]["enum"]) == statuses
    assert "{receivers}" in tool("pay")["description"], "the SDK lists receivers here"


def api_02_amounts_and_memos_follow_lg_cores_rules() -> None:
    props = tool("pay")["input_schema"]["properties"]
    amount = props["amount"]["pattern"]
    for good in ["0", "12", "12.50", "0.5", "500", "1.500"]:
        assert re.fullmatch(amount, good), good
    for bad in ["", "-1", "+1", "1e3", "01", "1.", ".5", " 1", "1 ", "1,5", "12\n"]:
        assert not re.fullmatch(amount, bad), repr(bad)

    memo = props["memo"]
    assert memo["minLength"] == 1
    assert memo["maxLength"] * 4 <= MEMO_DB_BYTES, "a memo at its longest still fits the database"
    for good in ["invoice 42", "a | b", "café ☕"]:
        assert re.fullmatch(memo["pattern"], good), good
    for bad in ["line\nbreak", "tab\there", "nul\x00", "del\x7f"]:
        assert not re.fullmatch(memo["pattern"], bad), repr(bad)

    payment_id = tool("payment_status")["input_schema"]["properties"]["payment_id"]["pattern"]
    assert re.fullmatch(payment_id, "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b")
    for bad in ["0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b", "pay_0190b1a27-c3d-7e4f-8a5b-6c7d8e9f0a1b",
                "pay_0190B1A2-7c3d-7e4f-8a5b-6c7d8e9f0a1b"]:
        assert not re.fullmatch(payment_id, bad), bad


def api_03_every_reason_is_unique_well_formed_and_says_nothing_was_paid() -> None:
    reasons = REASONS["reasons"]
    codes = [r["code"] for r in reasons]
    assert len(codes) == len(set(codes)), "duplicate codes"
    for r in reasons:
        assert set(r) == {"code", "outcomes", "sdk_retries", "message"}, r["code"]
        assert CODE_RE.fullmatch(r["code"]), r["code"]
        assert r["outcomes"] and set(r["outcomes"]) <= {"refused", "failed"}, r["code"]
        assert isinstance(r["sdk_retries"], bool), r["code"]
        message = r["message"]
        assert 1 <= len(message) <= 300 and message.endswith("."), r["code"]
        # Every refusal and failure moves no money; the model must be told so.
        assert "nothing was paid" in message, r["code"]


def resolve(schema: dict) -> dict:
    """Follows a local $ref (#/components/schemas/Name)."""
    while "$ref" in schema:
        name = schema["$ref"].removeprefix("#/components/schemas/")
        schema = API["components"]["schemas"][name]
    return schema


def problems(value, schema: dict, at: str = "$") -> list[str]:
    """What is wrong with `value` under `schema`: the JSON Schema subset the spec uses."""
    schema = resolve(schema)
    found = []
    if "enum" in schema and value not in schema["enum"]:
        return [f"{at}: {value!r} is not one of {schema['enum']}"]
    kind = schema.get("type")
    if kind == "object":
        if not isinstance(value, dict):
            return [f"{at}: not an object"]
        for key in schema.get("required", []):
            if key not in value:
                found.append(f"{at}: missing {key}")
        for key, item in value.items():
            if key in schema.get("properties", {}):
                found += problems(item, schema["properties"][key], f"{at}.{key}")
            elif schema.get("additionalProperties") is False:
                found.append(f"{at}: unknown field {key}")
    elif kind == "array":
        if not isinstance(value, list):
            return [f"{at}: not an array"]
        if len(value) > schema.get("maxItems", len(value)):
            found.append(f"{at}: more than {schema['maxItems']} items")
        for index, item in enumerate(value):
            found += problems(item, schema["items"], f"{at}[{index}]")
    elif kind == "string":
        if not isinstance(value, str):
            return [f"{at}: not a string"]
        if not schema.get("minLength", 0) <= len(value) <= schema.get("maxLength", len(value)):
            found.append(f"{at}: length {len(value)} out of range")
        if "pattern" in schema and not re.fullmatch(schema["pattern"], value):
            found.append(f"{at}: {value!r} does not match {schema['pattern']}")
    elif kind == "boolean":
        if not isinstance(value, bool):
            return [f"{at}: not a boolean"]
    elif kind == "integer":
        if not isinstance(value, int) or isinstance(value, bool):
            return [f"{at}: not an integer"]
        if value < schema.get("minimum", value):
            found.append(f"{at}: below {schema['minimum']}")
    return found


def operations():
    for path, methods in API["paths"].items():
        for method, operation in methods.items():
            yield path, method, operation


def api_10_every_worked_case_in_the_http_api_matches_its_schemas() -> None:
    schemas = API["components"]["schemas"]
    payment = schemas["Payment"]["properties"]
    assert payment["reason"]["enum"] == [r["code"] for r in REASONS["reasons"]], "reason codes"
    # The backend never says unconfirmed: only the SDK does, when it can't reach us.
    assert set(payment["status"]["enum"]) == set(TOOLS["statuses"]) - {"unconfirmed"}
    pattern = tool("payment_status")["input_schema"]["properties"]["payment_id"]["pattern"]
    assert payment["payment_id"]["pattern"] == pattern
    assert schemas["PaymentRequest"]["properties"]["payment_id"]["pattern"] == pattern
    assert schemas["Decimal"]["pattern"] == tool("pay")["input_schema"]["properties"]["amount"]["pattern"]

    cases = 0
    for path, method, operation in operations():
        for case in operation.get("x-cases", []):
            cases += 1
            name = f"{method.upper()} {path}: {case['name']}"
            request, response = case["request"], case["response"]
            documented = operation["responses"].get(str(response["status"]))
            assert documented, f"{name}: status {response['status']} is not documented"
            if "body" in request and request.get("valid", True):
                schema = operation["requestBody"]["content"]["application/json"]["schema"]
                assert not problems(request["body"], schema), f"{name}: {problems(request['body'], schema)}"
            if not request.get("valid", True):
                assert response["status"] in (400, 401), f"{name}: an invalid request is 400 or 401"
            schema = documented["content"]["application/json"]["schema"]
            assert not problems(response["body"], schema), f"{name}: {problems(response['body'], schema)}"
    assert cases >= 10, "every route has worked cases"


def all_refs(node):
    if isinstance(node, dict):
        for key, value in node.items():
            if key == "$ref":
                yield value
            else:
                yield from all_refs(value)
    elif isinstance(node, list):
        for item in node:
            yield from all_refs(item)


ORGANISATION = [{"organisation_api_key": []}, {"person_token": []}]
CALLERS = {"api_key", "person"}


def api_12_every_route_is_built_or_planned_and_says_who_may_call_it() -> None:
    schemas = API["components"]["schemas"]
    for target in all_refs(API):
        assert target.removeprefix("#/components/schemas/") in schemas, f"dangling $ref {target}"
    assert set(API["components"]["securitySchemes"]) == {"organisation_api_key", "person_token"}
    built = planned = 0
    for path, method, operation in operations():
        name = f"{method.upper()} {path}"
        # /healthz is built but has no body to compare, so no worked cases.
        has_cases = "x-cases" in operation or path == "/healthz"
        milestone = operation.get("x-milestone")
        assert has_cases != (milestone is not None), f"{name}: either worked cases (built) or x-milestone (planned)"
        if has_cases:
            built += 1
        else:
            planned += 1
            # A milestone after the agent API, or the website (D74).
            assert milestone == "website" or (isinstance(milestone, int) and milestone > 5), (
                f"{name}: names the milestone that builds it")
        for code in operation["responses"]:
            assert code.isdigit(), f"{name}: {code}"
        if path == "/v1/organisations":
            assert operation.get("security") == [], f"{name}: sign-up needs an invite, not a key"
            assert "x-roles" not in operation, f"{name}: nobody has a role before sign-up"
            continue
        if not operation.get("security"):
            # The agent's routes: payments and requests are signed with the agent's own key.
            assert has_cases, f"{name}: every agent route is built (milestone 5)"
            continue
        # D66: the organisation's software sends its API key; a person sends a token.
        assert operation["security"] == ORGANISATION, f"{name}: the API key or a person's token"
        # D67: members read and stop; only owners start or grant anything.
        roles = operation.get("x-roles")
        if method == "get" or path.endswith("/revoke"):
            assert roles == ["owner", "member"], f"{name}: owners and members"
        else:
            assert roles == ["owner"], f"{name}: owners only"
    assert built >= 8 and planned >= 8, (built, planned)


def signing_requests(node):
    """Every signing request inside an example's body."""
    if isinstance(node, dict):
        if "purpose" in node and "hash_hex" in node:
            yield node
        for value in node.values():
            yield from signing_requests(value)
    elif isinstance(node, list):
        for item in node:
            yield from signing_requests(item)


def api_13_every_planned_route_has_worked_examples_that_match_its_schemas_and_roles() -> None:
    examples = 0
    for path, method, operation in operations():
        name = f"{method.upper()} {path}"
        planned = "x-milestone" in operation
        if planned:
            assert operation.get("x-examples"), f"{name}: a planned route shows how it answers"
        else:
            assert "x-examples" not in operation, f"{name}: a built route has x-cases, not x-examples"
        # Built routes' cases are checked against the schemas by API-10; here, who calls.
        worked = operation.get("x-examples", []) + (
            operation.get("x-cases", []) if operation.get("security") else [])
        roles = operation.get("x-roles")
        for example in worked:
            examples += 1
            label = f"{name}: {example['name']}"
            request, response = example["request"], example["response"]
            documented = operation["responses"].get(str(response["status"]))
            assert documented, f"{label}: status {response['status']} is not documented"
            if planned:
                if "body" in request and request.get("valid", True):
                    schema = operation["requestBody"]["content"]["application/json"]["schema"]
                    assert not problems(request["body"], schema), f"{label}: {problems(request['body'], schema)}"
                if not request.get("valid", True):
                    assert response["status"] in (400, 401), f"{label}: an invalid request is 400 or 401"
                if "body" in response:
                    schema = documented["content"]["application/json"]["schema"]
                    assert not problems(response["body"], schema), f"{label}: {problems(response['body'], schema)}"
            caller = request.get("caller")
            if roles is None:
                assert caller is None, f"{label}: no caller before sign-up"
            else:
                assert caller and caller["kind"] in CALLERS, f"{label}: says who calls"
                # An API key acts as an owner (D67).
                role = "owner" if caller["kind"] == "api_key" else caller["role"]
                allowed = role in roles
                assert allowed == (response["status"] != 403), f"{label}: {role} vs {roles}"
            # D68: a signing request carries what is signed, never a bare hash.
            for request_ in signing_requests(response.get("body")):
                if request_["purpose"] == "open_account":
                    assert request_.get("topology_transactions_b64"), f"{label}: the topology to sign"
                    assert "prepared_transaction_b64" not in request_, f"{label}: no prepared transaction"
                else:
                    assert request_.get("prepared_transaction_b64"), f"{label}: the transaction to sign"
                    assert request_.get("hashing_scheme_version"), f"{label}: its hashing scheme"
                    assert "topology_transactions_b64" not in request_, f"{label}: no topology"
    assert examples >= 20, examples


CHECKS = [
    api_01_the_model_sees_exactly_pay_and_payment_status_with_closed_inputs,
    api_02_amounts_and_memos_follow_lg_cores_rules,
    api_03_every_reason_is_unique_well_formed_and_says_nothing_was_paid,
    api_10_every_worked_case_in_the_http_api_matches_its_schemas,
    api_12_every_route_is_built_or_planned_and_says_who_may_call_it,
    api_13_every_planned_route_has_worked_examples_that_match_its_schemas_and_roles,
]


def main() -> int:
    failed = 0
    for check in CHECKS:
        try:
            check()
        except AssertionError as error:
            failed += 1
            print(f"FAIL {check.__name__}: {error}")
    if failed:
        print(f"spec_check: {failed} of {len(CHECKS)} checks failed")
        return 1
    cases = sum(len(op.get("x-cases", [])) for _, _, op in operations())
    planned = sum("x-milestone" in op for _, _, op in operations())
    examples = sum(len(op.get("x-examples", [])) for _, _, op in operations())
    print(f"spec_check: {len(TOOLS['tools'])} tools, {len(REASONS['reasons'])} reasons, "
          f"{cases} HTTP cases, and {planned} planned routes with {examples} examples are consistent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
