"""SDK-06..09, SDK-11: `pay` and `payment_status` against a stub of the agent routes
over HTTP (L3). The stub checks every signature."""

import json
import re

import pytest
from stub_api import DROP, StubApi

from liquidgate import Agent, AgentKey, Config, spec

PAYMENT_ID = re.compile(r"^pay_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
MODEL_KEYS = {"payment_id", "status", "reason", "message", "receiver", "amount", "memo"}
NOW = 1_900_000_000.0


def config(url: str, **extra) -> Config:
    data = {
        "base_url": url,
        "registration_id": "reg-0001",
        "sender": "org-1::1220aaaa",
        "provider": "c8-validator::1220bbbb",
        "instruments": {
            "CC": {"admin": "DSO::1220dso", "id": "Amulet", "decimals": 10},
            "cETH": {"admin": "DSO::1220dso", "id": "cETH", "decimals": 8},
        },
        "receivers": {
            "Vendor A": {"address": "vendor-a::1220cccc", "instrument": "CC"},
            "Vendor B": {"address": "vendor-b::1220dddd", "instrument": "cETH"},
        },
    }
    data.update(extra)
    return Config.from_dict(data)


class Clock:
    def __init__(self) -> None:
        self.now = NOW

    def __call__(self) -> float:
        self.now += 1
        return self.now


@pytest.fixture
def world(tmp_path):
    key = AgentKey.from_secret_hex("07" * 32)
    stub = StubApi(key.public_key_der_hex())
    waits = []
    agent = Agent(config(stub.url), key, sleep=waits.append, clock=Clock())
    yield agent, stub, waits
    stub.close()


def refused(reason: str, next_nonce: int | None = None) -> tuple:
    body = {"payment_id": "x", "status": "refused", "reason": reason}
    if next_nonce is not None:
        body["next_nonce"] = next_nonce
    return (422, body)


def test_sdk_06_pay_makes_the_id_first_fetches_the_fee_signs_and_submits(world):
    agent, stub, _ = world
    stub.fees = [{"instrument_admin": "DSO::1220dso", "instrument_id": "Amulet", "amount": "0.1"}]
    result = agent.pay("Vendor A", "12.50", "Dataset licence, invoice 42")
    assert result == {
        "payment_id": result["payment_id"],
        "status": "pending",
        "message": spec.status_message("pending"),
        "receiver": "Vendor A",
        "amount": "12.50",
        "memo": "Dataset licence, invoice 42",
    }
    assert PAYMENT_ID.match(result["payment_id"])
    assert stub.fee_requests == 1
    sent = stub.payments[0]
    assert sent["verified"]
    payment = sent["body"]["payment"]
    assert sent["body"]["payment_id"] == result["payment_id"]
    assert (payment["receiver"], payment["amount"], payment["nonce"]) == ("vendor-a::1220cccc", "12.5", 0)
    assert payment["fees"] == stub.fees
    assert payment["expiry_micros"] == int((NOW + 1) * 1_000_000) + 300_000_000

    # The next payment signs the nonce Liquid Gate gave back, in cETH at 8 decimals.
    second = agent.pay("Vendor B", "0.00000001", "one satoshi of cETH")
    assert second["status"] == "pending"
    assert stub.payments[1]["body"]["payment"]["nonce"] == 1
    assert stub.payments[1]["body"]["payment"]["amount"] == "0.00000001"


def test_sdk_06_the_model_sees_no_rail_fee_nonce_key_or_address(world):
    agent, stub, _ = world
    result = agent.pay("Vendor A", "1", "a test")
    assert set(result) <= MODEL_KEYS
    text = json.dumps(result)
    for secret in ["vendor-a::", "canton", "nonce", "org-1::", "c8-validator::", "3056"]:
        assert secret not in text


def test_sdk_07_a_lost_answer_is_retried_with_the_same_bytes_under_the_same_id(world):
    agent, stub, waits = world
    stub.payment_script = [DROP, (503, {"error": "unavailable", "detail": "busy"})]
    result = agent.pay("Vendor A", "10", "invoice 7")
    assert result["status"] == "pending"
    assert len(stub.payments) == 3
    assert stub.payments[0]["raw"] == stub.payments[1]["raw"] == stub.payments[2]["raw"]
    assert stub.payments[0]["body"]["payment_id"] == result["payment_id"]
    assert waits == [0.5, 1.0]


def test_sdk_07_no_answer_after_three_tries_is_unconfirmed(world):
    agent, stub, _ = world
    stub.payment_script = [DROP, DROP, (500, {"error": "internal", "detail": ""})]
    result = agent.pay("Vendor A", "10", "invoice 8")
    assert result["status"] == "unconfirmed"
    assert result["message"] == spec.status_message("unconfirmed")
    assert "Do not pay again" in result["message"]
    assert len({p["raw"] for p in stub.payments}) == 1


def test_sdk_07_a_400_or_401_is_not_retried(world):
    agent, stub, _ = world
    for status in (400, 401):
        stub.payment_script = [(status, {"error": "invalid_request", "detail": "x"})]
        before = len(stub.payments)
        result = agent.pay("Vendor A", "10", "invoice 9")
        assert (result["status"], result["reason"]) == ("refused", "invalid_request")
        assert len(stub.payments) == before + 1


def test_sdk_08_wrong_nonce_fee_changed_and_expired_are_re_signed_under_a_new_id(world):
    agent, stub, _ = world
    stub.payment_script = [refused("wrong_nonce", 5)]
    result = agent.pay("Vendor A", "10", "invoice 10")
    first, second = stub.payments[0]["body"], stub.payments[1]["body"]
    assert result["status"] == "pending"
    assert second["payment"]["nonce"] == 5
    assert first["payment_id"] != second["payment_id"] == result["payment_id"]

    stub.fees = [{"instrument_admin": "DSO::1220dso", "instrument_id": "Amulet", "amount": "0.1"}]
    stub.payment_script = [refused("fee_changed", 6)]
    original_fees = stub.fees
    result = agent.pay("Vendor A", "10", "invoice 11")
    assert result["status"] == "pending"
    assert stub.payments[-1]["body"]["payment"]["fees"] == original_fees
    assert stub.fee_requests >= 3

    stub.payment_script = [refused("expired", 7)]
    result = agent.pay("Vendor A", "10", "invoice 12")
    expired, renewed = stub.payments[-2]["body"]["payment"], stub.payments[-1]["body"]["payment"]
    assert result["status"] == "pending"
    assert renewed["expiry_micros"] > expired["expiry_micros"]
    assert all(p["verified"] for p in stub.payments)


def test_sdk_08_at_most_two_re_signs(world):
    agent, stub, _ = world
    stub.payment_script = [refused("wrong_nonce", 1), refused("wrong_nonce", 2), refused("wrong_nonce", 3)]
    result = agent.pay("Vendor A", "10", "invoice 13")
    assert (result["status"], result["reason"]) == ("refused", "wrong_nonce")
    assert len(stub.payments) == 3
    assert len({p["body"]["payment_id"] for p in stub.payments}) == 3


def test_sdk_08_other_refusals_reach_the_model_with_their_message(world):
    agent, stub, _ = world
    for reason in ["over_daily_limit", "receiver_not_allowed", "possible_duplicate", "agent_revoked", "too_many_pending"]:
        stub.payment_script = [refused(reason, 0)]
        before = len(stub.payments)
        result = agent.pay("Vendor A", "10", f"for {reason}")
        assert result["status"] == "refused"
        assert result["reason"] == reason
        assert result["message"] == spec.reason_message(reason)
        assert len(stub.payments) == before + 1, "not re-signed"


def test_sdk_08_the_next_nonce_survives_a_restart_through_the_state_file(tmp_path):
    key = AgentKey.from_secret_hex("07" * 32)
    stub = StubApi(key.public_key_der_hex())
    try:
        cfg = config(stub.url, state_file="state.json")
        cfg = Config.from_dict({**json.loads(json.dumps({
            "base_url": stub.url, "registration_id": "reg-0001", "sender": "org-1::1220aaaa",
            "provider": "c8-validator::1220bbbb",
            "instruments": {"CC": {"admin": "DSO::1220dso", "id": "Amulet", "decimals": 10}},
            "receivers": {"Vendor A": {"address": "vendor-a::1220cccc", "instrument": "CC"}},
            "state_file": "state.json",
        }))}, tmp_path)
        Agent(cfg, key, sleep=lambda s: None).pay("Vendor A", "1", "first")
        assert json.loads((tmp_path / "state.json").read_text()) == {"next_nonce": 1}
        Agent(cfg, key, sleep=lambda s: None).pay("Vendor A", "1", "second")
        assert stub.payments[1]["body"]["payment"]["nonce"] == 1
    finally:
        stub.close()


def test_sdk_09_payment_status_signs_each_request_and_maps_every_answer(world):
    agent, stub, _ = world
    pid = "pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b"
    known = {"payment_id": pid, "receiver": "vendor-a::1220cccc", "amount": "10", "memo": "invoice 1"}
    stub.status_script = [
        (200, {**known, "status": "pending"}),
        (200, {**known, "status": "settled"}),
        (200, {**known, "status": "failed", "reason": "earlier_payment_failed"}),
        (200, {**known, "receiver": "somebody-else::1220ffff", "status": "settled"}),
        (422, {"payment_id": pid, "status": "refused", "reason": "receiver_not_allowed"}),
    ]
    answers = [agent.payment_status(pid) for _ in range(4)]
    assert [a["status"] for a in answers] == ["pending", "settled", "failed", "settled"]
    assert answers[0] == {
        "payment_id": pid, "status": "pending", "message": spec.status_message("pending"),
        "receiver": "Vendor A", "amount": "10", "memo": "invoice 1",
    }
    assert answers[2]["message"] == spec.reason_message("earlier_payment_failed")
    assert "receiver" not in answers[3], "an address the config doesn't know is not shown"
    # A refused payment's status comes back as 422, with the reason.
    rejected = agent.payment_status(pid)
    assert (rejected["status"], rejected["reason"]) == ("refused", "receiver_not_allowed")
    assert rejected["message"] == spec.reason_message("receiver_not_allowed")
    assert all(r["verified"] for r in stub.status_requests)
    assert len({r["headers"]["lg-nonce"] for r in stub.status_requests}) == len(stub.status_requests)
    gone = agent.payment_status("pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1d")
    assert (gone["status"], gone["reason"]) == ("refused", "not_received")


def test_sdk_09_status_retries_with_a_fresh_signature_then_reports_unconfirmed(world):
    agent, stub, _ = world
    stub.status_script = [DROP, DROP, DROP]
    result = agent.payment_status("pay_0190b1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b")
    assert result["status"] == "unconfirmed"
    assert len({r["headers"]["lg-nonce"] for r in stub.status_requests}) == 3


def test_sdk_11_the_models_mistakes_are_refused_locally_and_nothing_is_sent(world):
    agent, stub, _ = world
    cases = [
        (("Vendor Z", "10", "x"), "receiver_not_allowed"),
        (("Vendor A", "1e3", "x"), "invalid_request"),
        (("Vendor A", "-1", "x"), "invalid_request"),
        (("Vendor A", "0", "x"), "invalid_request"),
        (("Vendor A", "0.00000000001", "x"), "invalid_request"),
        (("Vendor B", "0.000000001", "x"), "invalid_request"),
        (("Vendor A", 10, "x"), "invalid_request"),
        (("Vendor A", "10", ""), "invalid_request"),
        (("Vendor A", "10", "x" * 257), "invalid_request"),
        (("Vendor A", "10", "tab\there"), "invalid_request"),
    ]
    for args, reason in cases:
        result = agent.pay(*args)
        assert (result["status"], result["reason"]) == ("refused", reason), args
        assert PAYMENT_ID.match(result["payment_id"])
        assert result["message"] == spec.reason_message(reason)
    assert stub.payments == [] and stub.fee_requests == 0
    assert agent.payment_status("not-a-payment-id")["reason"] == "not_received"
    assert stub.status_requests == []
