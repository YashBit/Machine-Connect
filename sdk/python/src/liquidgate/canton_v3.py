"""The Canton v3 signed payment: its fields and canonical message, exactly as `lg-core`
builds them (`crates/lg-core/src/canton_v3/`, BUILD_README §3.3) and C8's Daml checks:

    c8/signed-batch/v3|sender|provider|registration_id|receiver|amount|instrument_admin|
    instrument_id|fees|nonce|expiry_micros|memo

Every field is checked when a `Payment` is built, so building its message can't fail.
The rules keep the split unique (D5, D17): no `|` before the memo, which comes last; no
`,` or `:` in an instrument id. A memo may be empty here; admission requires one.
"""

import unicodedata
from dataclasses import dataclass

from . import amounts

PREFIX = "c8/signed-batch/v3"
MAX_ID_LEN = 255
MAX_MEMO_LEN = 1024
MAX_CANTON_DECIMALS = 10
MAX_SIGNED_FEES = 16
_I64_MAX = 2**63 - 1


class FieldError(ValueError):
    """Why a field can't be signed."""


def _check(field: str, value: str, may_be_empty: bool, max_len: int, allowed) -> str:
    if not isinstance(value, str):
        raise FieldError(f"{field} must be text")
    if not value and not may_be_empty:
        raise FieldError(f"{field} is empty")
    if len(value.encode("utf-8")) > max_len:
        raise FieldError(f"{field} is longer than {max_len} bytes")
    for c in value:
        if not allowed(c):
            raise FieldError(f"{field} contains {c!r}")
    return value


def _party_char(c: str) -> bool:
    return c.isascii() and (c.isalnum() or c in ":-_")


def _id_char(c: str) -> bool:
    return "!" <= c <= "~" and c != "|"


def _instrument_id_char(c: str) -> bool:
    return _id_char(c) and c not in ":,"


def _memo_char(c: str) -> bool:
    return unicodedata.category(c) != "Cc"


def party_id(value: str) -> str:
    """A party id: letters, digits, `:`, `-`, `_`."""
    return _check("party id", value, False, MAX_ID_LEN, _party_char)


def registration_id(value: str) -> str:
    """A registration id: visible ASCII except `|`."""
    return _check("registration id", value, False, MAX_ID_LEN, _id_char)


def instrument_id(value: str) -> str:
    """An instrument id: visible ASCII except `|`, `:` and `,`."""
    return _check("instrument id", value, False, MAX_ID_LEN, _instrument_id_char)


def memo(value: str) -> str:
    """A memo: anything but control characters, at most 1024 bytes; may be empty here."""
    return _check("memo", value, True, MAX_MEMO_LEN, _memo_char)


@dataclass(frozen=True)
class Instrument:
    """An asset on Canton: its admin party, its id and its decimals (at most 10)."""

    admin: str
    id: str
    decimals: int

    def __post_init__(self) -> None:
        party_id(self.admin)
        instrument_id(self.id)
        if not isinstance(self.decimals, int) or not 0 <= self.decimals <= MAX_CANTON_DECIMALS:
            raise FieldError(f"an instrument has at most {MAX_CANTON_DECIMALS} decimals")


@dataclass(frozen=True)
class SignedFee:
    """One fee the payment signs: its instrument and amount in base units (may be 0)."""

    instrument: Instrument
    units: int

    def __post_init__(self) -> None:
        if not isinstance(self.units, int) or not 0 <= self.units <= amounts.MAX_UNITS:
            raise FieldError("a fee is out of range")

    def render(self) -> str:
        """`admin:id:amount`, the amount like Daml's `show @Decimal`."""
        amount = amounts.to_daml_show(self.units, self.instrument.decimals)
        return f"{self.instrument.admin}:{self.instrument.id}:{amount}"


@dataclass(frozen=True)
class Payment:
    """Every field of a v3 payment, each checked."""

    sender: str
    provider: str
    registration_id: str
    receiver: str
    units: int
    instrument: Instrument
    fees: tuple
    nonce: int
    expiry_micros: int
    memo: str

    def __post_init__(self) -> None:
        party_id(self.sender)
        party_id(self.provider)
        registration_id(self.registration_id)
        party_id(self.receiver)
        if not isinstance(self.units, int) or not 0 < self.units <= amounts.MAX_UNITS:
            raise FieldError("a payment's amount must be above zero and in range")
        if len(self.fees) > MAX_SIGNED_FEES:
            raise FieldError(f"{len(self.fees)} fees is more than {MAX_SIGNED_FEES}")
        seen = set()
        for fee in self.fees:
            key = (fee.instrument.admin, fee.instrument.id)
            if key in seen:
                raise FieldError(f"two fees in {key[0]}:{key[1]}")
            seen.add(key)
        if not isinstance(self.nonce, int) or not 0 <= self.nonce <= _I64_MAX:
            raise FieldError("the nonce is out of range")
        if not isinstance(self.expiry_micros, int) or not 0 < self.expiry_micros <= _I64_MAX:
            raise FieldError("the expiry must be above zero")
        memo(self.memo)


def canonical_message(p: Payment) -> str:
    """The exact text an agent signs for `p`."""
    return "|".join(
        [
            PREFIX,
            p.sender,
            p.provider,
            p.registration_id,
            p.receiver,
            amounts.to_daml_show(p.units, p.instrument.decimals),
            p.instrument.admin,
            p.instrument.id,
            ",".join(fee.render() for fee in p.fees),
            str(p.nonce),
            str(p.expiry_micros),
            p.memo,
        ]
    )
