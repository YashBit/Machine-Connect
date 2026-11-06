#!/usr/bin/env python3
"""Checks spec/agent-tools.json and spec/reasons.json (milestone 5, scenarios API-01..03).

The two files are the contract between the model, the SDK and the backend: what the
model can call, what it gets back, and every reason a payment can be refused or fail.
This keeps them well formed and consistent with each other and with lg-core's rules.
A Rust test in each crate that emits reason codes checks those against the same file
(API-04). Standard library only.

Run from anywhere in the repo: python3 tools/spec_check.py
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = json.loads((ROOT / "spec" / "agent-tools.json").read_text(encoding="utf-8"))
REASONS = json.loads((ROOT / "spec" / "reasons.json").read_text(encoding="utf-8"))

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


CHECKS = [
    api_01_the_model_sees_exactly_pay_and_payment_status_with_closed_inputs,
    api_02_amounts_and_memos_follow_lg_cores_rules,
    api_03_every_reason_is_unique_well_formed_and_says_nothing_was_paid,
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
    print(f"spec_check: {len(TOOLS['tools'])} tools and {len(REASONS['reasons'])} reasons are consistent")
    return 0


if __name__ == "__main__":
    sys.exit(main())
