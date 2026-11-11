"""SDK-03: the SDK refuses what lg-core refuses: ids, memo, fees, nonce, expiry and
amounts (`crates/lg-core/src/canton_v3/fields.rs`, `amount.rs`)."""

import pytest

from liquidgate import amounts, canton_v3
from liquidgate.canton_v3 import FieldError

CC = canton_v3.Instrument("dso::1220dddd", "Amulet", 10)


def payment(**changes) -> canton_v3.Payment:
    fields = dict(
        sender="org-1::1220aaaa", provider="c8-validator::1220bbbb", registration_id="reg-0001",
        receiver="vendor-a::1220cccc", units=10 * 10**10, instrument=CC, fees=(), nonce=3,
        expiry_micros=1_761_650_000_000_000, memo="Dataset licence | invoice 42",
    )
    fields.update(changes)
    return canton_v3.Payment(**fields)


def test_sdk_03_the_message_is_in_v3_field_order():
    p = payment(fees=(canton_v3.SignedFee(CC, amounts.parse("0.25", 10)),))
    assert canton_v3.canonical_message(p) == (
        "c8/signed-batch/v3|org-1::1220aaaa|c8-validator::1220bbbb|reg-0001"
        "|vendor-a::1220cccc|10.0|dso::1220dddd|Amulet|dso::1220dddd:Amulet:0.25|3"
        "|1761650000000000|Dataset licence | invoice 42"
    )


@pytest.mark.parametrize("changes", [
    dict(sender=""), dict(sender="a b"), dict(sender="a|b"), dict(sender="x" * 256),
    dict(registration_id=""), dict(registration_id="r|1"), dict(registration_id="r 1"),
    dict(receiver="é"), dict(units=0), dict(units=10**38), dict(nonce=-1), dict(nonce=2**63),
    dict(expiry_micros=0), dict(expiry_micros=2**63), dict(memo="tab\there"), dict(memo="é" * 513),
])
def test_sdk_03_fields_lg_core_refuses_are_refused(changes):
    with pytest.raises(FieldError):
        payment(**changes)


def test_sdk_03_ids_memo_and_fees_take_what_lg_core_takes():
    assert payment(memo="").memo == ""
    assert payment(memo="a | b ✓").memo == "a | b ✓"
    assert payment(sender="x" * 255).sender == "x" * 255
    for bad_id in ["Amu|let", "Amu:let", "Amu,let", ""]:
        with pytest.raises(FieldError):
            canton_v3.Instrument("dso::1220dddd", bad_id, 10)
    with pytest.raises(FieldError):
        canton_v3.Instrument("dso::1220dddd", "Amulet", 11)
    fee = lambda i: canton_v3.SignedFee(canton_v3.Instrument("dso::1220dddd", f"T{i}", 10), 1)  # noqa: E731
    assert len(payment(fees=tuple(fee(i) for i in range(16))).fees) == 16
    with pytest.raises(FieldError):
        payment(fees=tuple(fee(i) for i in range(17)))
    with pytest.raises(FieldError):
        payment(fees=(fee(1), fee(1)))


def test_sdk_03_amounts_parse_strictly_and_render_both_ways():
    good = {"10": 10 * 10**6, "10.5": 10_500_000, "1.500000000": 1_500_000, "0": 0, "0.000001": 1}
    for text, units in good.items():
        assert amounts.parse(text, 6) == units, text
    for text in ["", "-1", "+1", "1e3", " 1", "1 ", "01", "1.", ".5", "1.2.3", "١", "0.0000001"]:
        with pytest.raises(amounts.AmountError):
            amounts.parse(text, 6)
    assert amounts.parse("9" * 38, 0) == amounts.MAX_UNITS
    with pytest.raises(amounts.AmountError):
        amounts.parse("1" + "0" * 38, 0)
    with pytest.raises(amounts.AmountError):
        amounts.parse("1", 19)
    assert amounts.to_plain(10_500_000, 6) == "10.5"
    assert amounts.to_plain(10 * 10**6, 6) == "10"
    assert amounts.to_daml_show(10 * 10**6, 6) == "10.0"
    assert amounts.to_daml_show(1, 10) == "0.0000000001"
