"""SDK-01: the SDK's messages and signatures match the golden vectors that `lg-core`
passes: the same files, read from `tests/golden/`. Compare messages, verify signatures,
never compare signature bytes."""

import pytest

from liquidgate import amounts, canton_v3, keys, request_v1


def payment_from(fields: dict) -> canton_v3.Payment:
    instrument = canton_v3.Instrument(fields["instrument_admin"], fields["instrument_id"], fields["decimals"])
    fees = tuple(
        canton_v3.SignedFee(
            canton_v3.Instrument(fee["admin"], fee["id"], fee["decimals"]),
            amounts.parse(fee["amount"], fee["decimals"]),
        )
        for fee in fields["fees"]
    )
    return canton_v3.Payment(
        sender=fields["sender"],
        provider=fields["provider"],
        registration_id=fields["registration_id"],
        receiver=fields["receiver"],
        units=amounts.parse(fields["amount"], fields["decimals"]),
        instrument=instrument,
        fees=fees,
        nonce=fields["nonce"],
        expiry_micros=fields["expiry_micros"],
        memo=fields["memo"],
    )


def test_sdk_01_decimals_render_like_daml_show(canton_v3_vectors):
    for case in canton_v3_vectors["decimal_cases"]:
        if case.get("refused"):
            with pytest.raises(amounts.AmountError):
                amounts.parse(case["input"], 10)
        else:
            units = amounts.parse(case["input"], 10)
            assert amounts.to_daml_show(units, 10) == case["show"], case


def test_sdk_01_canton_v3_messages_match_byte_for_byte_and_signatures_verify_exactly_when_they_should(canton_v3_vectors):
    public = canton_v3_vectors["public_key_der_hex"]
    checked = 0
    for case in canton_v3_vectors["cases"]:
        message = canton_v3.canonical_message(payment_from(case["fields"]))
        if "expected_message" in case:
            assert message == case["expected_message"], case["name"]
            checked += 1
        if "signature_der_hex" in case:
            verified = keys.verify(public, message.encode("utf-8"), case["signature_der_hex"])
            assert verified == case["must_verify"], case["name"]
            checked += 1
    assert checked >= 10


def test_sdk_01_request_v1_messages_match_and_signatures_verify_exactly_when_they_should(request_v1_vectors):
    public = request_v1_vectors["public_key_der_hex"]
    for case in request_v1_vectors["cases"]:
        fields = request_v1.RequestFields.new(
            case["registration_id"], case["timestamp"], case["nonce"], case["method"], case["path"],
            bytes.fromhex(case["body_hex"]),
        )
        message = request_v1.canonical_message(fields)
        if case["must_verify"]:
            assert message == case["expected_message"], case["name"]
        verified = keys.verify(public, message.encode("utf-8"), case["signature_der_hex"])
        assert verified == case["must_verify"], case["name"]
    for case in request_v1_vectors["refused"]:
        with pytest.raises(request_v1.RequestError):
            request_v1.RequestFields.new(
                case["registration_id"], case["timestamp"], case["nonce"], case["method"], case["path"],
                bytes.fromhex(case["body_hex"]),
            )
