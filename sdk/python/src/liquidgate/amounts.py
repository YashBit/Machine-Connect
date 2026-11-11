"""Amounts as integer base units, exactly as `lg-core` reads and writes them
(`crates/lg-core/src/amount.rs`).

Text is parsed strictly: digits, at most one `.`, no sign, exponent, spaces or leading
zeros. Trailing zeros past the instrument's decimals are accepted (they add no
precision); a non-zero digit past them is refused, never rounded (D2). Floats never
appear (rule 4).
"""

MAX_DECIMALS = 18
"""The most decimals any instrument may have."""

MAX_UNITS = 10**38 - 1
"""The largest amount, in base units: it fits Postgres' NUMERIC(38,0)."""

_DIGITS = frozenset("0123456789")


class AmountError(ValueError):
    """Why a text is not an amount at these decimals."""


def _all_digits(text: str) -> bool:
    return bool(text) and all(c in _DIGITS for c in text)


def parse(text: str, decimals: int) -> int:
    """`text` as base units of an instrument with `decimals` decimals."""
    if not 0 <= decimals <= MAX_DECIMALS:
        raise AmountError(f"an instrument has at most {MAX_DECIMALS} decimals, not {decimals}")
    whole, dot, frac = text.partition(".")
    if not _all_digits(whole) or (len(whole) > 1 and whole.startswith("0")):
        raise AmountError(f"{text!r} is not a decimal number")
    if dot and not _all_digits(frac):
        raise AmountError(f"{text!r} is not a decimal number")
    significant = frac.rstrip("0")
    if len(significant) > decimals:
        raise AmountError(f"{text!r} has more than {decimals} decimals")
    if len(whole) > 38:
        raise AmountError(f"{text!r} is out of range")
    units = int(whole) * 10**decimals + int(significant or "0") * 10 ** (decimals - len(significant))
    if units > MAX_UNITS:
        raise AmountError(f"{text!r} is out of range")
    return units


def to_plain(units: int, decimals: int) -> str:
    """The shortest exact decimal: `10`, `10.5`, `0.000001`. What goes on the wire."""
    if not 0 <= units <= MAX_UNITS:
        raise AmountError(f"{units} base units is out of range")
    scale = 10**decimals
    whole, frac = divmod(units, scale)
    if frac == 0:
        return str(whole)
    return f"{whole}.{str(frac).rjust(decimals, '0').rstrip('0')}"


def to_daml_show(units: int, decimals: int) -> str:
    """Like Daml's `show @Decimal`: always a decimal digit (`10.0`). Used in the Canton
    v3 message."""
    plain = to_plain(units, decimals)
    return plain if "." in plain else plain + ".0"
