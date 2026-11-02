//! Amounts as integer base units (BUILD_README §2 "Amounts", rule 4).
//!
//! An [`Amount`] is a whole number of an instrument's smallest unit. It never carries
//! its own decimals: those belong to the instrument, and every conversion to or from
//! text takes them explicitly.
//!
//! What this module guarantees:
//! - no floats anywhere;
//! - an amount is never negative and never above [`MAX_UNITS`], so it always fits
//!   Postgres `NUMERIC(38,0)`;
//! - text input is strict: ASCII digits, at most one `.`, no sign, exponent,
//!   whitespace or leading zeros;
//! - a value with more precision than the instrument's decimals is refused, never
//!   rounded. Trailing zeros add no precision: `"1.500"` is accepted for a 2-decimal
//!   instrument, `"1.505"` is not (decision D2).

use thiserror::Error;

/// The most decimals an instrument may have (CC: 10, USDC: 6, ETH-style tokens: 18).
pub const MAX_DECIMALS: u8 = 18;

/// The largest amount, in base units: 10^38 − 1, the most `NUMERIC(38,0)` holds.
pub const MAX_UNITS: i128 = 10i128.pow(38) - 1;

/// Why an amount was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AmountError {
    /// The text is not a plain non-negative decimal number.
    #[error("not a plain decimal amount: {0:?}")]
    Malformed(String),
    /// The text has a non-zero digit beyond the instrument's decimals.
    #[error("{input:?} has more precision than the instrument's {decimals} decimals")]
    OverPrecise {
        /// The text that was refused.
        input: String,
        /// The instrument's decimals.
        decimals: u8,
    },
    /// The value is above [`MAX_UNITS`] base units.
    #[error("amount out of range")]
    OutOfRange,
    /// A subtraction would go below zero.
    #[error("amount would be negative")]
    Negative,
    /// A payment amount is zero.
    #[error("a payment amount must be above zero")]
    Zero,
    /// An instrument was declared with more than [`MAX_DECIMALS`] decimals.
    #[error("{0} decimals is more than the maximum of {MAX_DECIMALS}")]
    TooManyDecimals(u8),
}

/// An instrument's number of decimals, at most [`MAX_DECIMALS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Decimals(u8);

impl Decimals {
    /// Daml's `Decimal` (`Numeric 10`), used by CC.
    pub const DAML_DECIMAL: Decimals = Decimals(10);

    /// Checks and wraps an instrument's decimals.
    pub const fn new(decimals: u8) -> Result<Self, AmountError> {
        if decimals > MAX_DECIMALS {
            Err(AmountError::TooManyDecimals(decimals))
        } else {
            Ok(Decimals(decimals))
        }
    }

    /// The number of decimals.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// 10^decimals: how many base units make one whole unit.
    const fn scale(self) -> i128 {
        10i128.pow(self.0 as u32)
    }
}

/// A non-negative amount in base units, at most [`MAX_UNITS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Amount(i128);

impl Amount {
    /// Zero base units.
    pub const ZERO: Amount = Amount(0);

    /// Wraps a count of base units, refusing negatives and values above [`MAX_UNITS`].
    pub const fn from_units(units: i128) -> Result<Self, AmountError> {
        if units < 0 {
            Err(AmountError::Negative)
        } else if units > MAX_UNITS {
            Err(AmountError::OutOfRange)
        } else {
            Ok(Amount(units))
        }
    }

    /// The amount in base units (what the database stores).
    pub const fn units(self) -> i128 {
        self.0
    }

    /// True for zero base units.
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Adds two amounts, refusing a result above [`MAX_UNITS`].
    pub const fn checked_add(self, other: Amount) -> Result<Amount, AmountError> {
        // Both are at most MAX_UNITS (< i128::MAX / 2), so the sum cannot overflow i128.
        Amount::from_units(self.0 + other.0)
    }

    /// Subtracts, refusing a negative result.
    pub const fn checked_sub(self, other: Amount) -> Result<Amount, AmountError> {
        Amount::from_units(self.0 - other.0)
    }

    /// Parses a decimal string (the wire format) for an instrument with `decimals`.
    pub fn parse(input: &str, decimals: Decimals) -> Result<Amount, AmountError> {
        let malformed = || AmountError::Malformed(input.to_owned());

        let (int_part, frac_part) = match input.split_once('.') {
            Some((int_part, frac_part)) => (int_part, Some(frac_part)),
            None => (input, None),
        };

        if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(malformed());
        }
        if int_part.len() > 1 && int_part.starts_with('0') {
            return Err(malformed());
        }
        let frac = match frac_part {
            None => "",
            Some(f) if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) => {
                return Err(malformed());
            }
            Some(f) => f,
        };

        // Trailing zeros carry no precision; a non-zero digit past `decimals` does.
        let significant = frac.trim_end_matches('0');
        let places = usize::from(decimals.get());
        if significant.len() > places {
            return Err(AmountError::OverPrecise {
                input: input.to_owned(),
                decimals: decimals.get(),
            });
        }

        // More than 38 integer digits can never fit; stop before any arithmetic.
        if int_part.len() > 38 {
            return Err(AmountError::OutOfRange);
        }

        let whole = digits_to_i128(int_part).ok_or(AmountError::OutOfRange)?;
        let whole_units = whole
            .checked_mul(decimals.scale())
            .ok_or(AmountError::OutOfRange)?;

        // `significant` has at most `places` (≤ 18) digits, so this cannot overflow.
        let missing_places = (places - significant.len()) as u32;
        let frac_units = digits_to_i128(significant).unwrap_or(0) * 10i128.pow(missing_places);

        let units = whole_units
            .checked_add(frac_units)
            .ok_or(AmountError::OutOfRange)?;
        Amount::from_units(units)
    }

    /// The shortest exact decimal string: `10`, `10.5`, `0.000001`.
    /// This is what Liquid Gate sends on the wire.
    pub fn to_plain_string(self, decimals: Decimals) -> String {
        let scale = decimals.scale();
        let whole = self.0 / scale;
        let frac = self.0 % scale;
        if frac == 0 {
            return whole.to_string();
        }
        let padded = format!("{frac:0width$}", width = usize::from(decimals.get()));
        format!("{whole}.{}", padded.trim_end_matches('0'))
    }

    /// The rendering of Daml's `show @Decimal`: like [`Amount::to_plain_string`] but
    /// always with at least one decimal digit: `10.0`, `15.0`, `0.1234567891`.
    /// Used in the Canton v3 canonical message (BUILD_README §3.3).
    pub fn to_daml_show(self, decimals: Decimals) -> String {
        let plain = self.to_plain_string(decimals);
        if plain.contains('.') {
            plain
        } else {
            plain + ".0"
        }
    }
}

/// An amount above zero: what a payment moves. Fees, budgets and totals may be zero;
/// a payment may not (scenario AMT-08).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PositiveAmount(Amount);

impl PositiveAmount {
    /// Refuses zero.
    pub const fn new(amount: Amount) -> Result<Self, AmountError> {
        if amount.is_zero() {
            Err(AmountError::Zero)
        } else {
            Ok(PositiveAmount(amount))
        }
    }

    /// The underlying amount.
    pub const fn get(self) -> Amount {
        self.0
    }
}

/// Reads ASCII digits into an i128; `None` on overflow or for an empty string.
fn digits_to_i128(digits: &str) -> Option<i128> {
    if digits.is_empty() {
        return None;
    }
    digits.bytes().try_fold(0i128, |acc, b| {
        acc.checked_mul(10)?.checked_add(i128::from(b - b'0'))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn d(n: u8) -> Decimals {
        Decimals::new(n).unwrap()
    }

    #[test]
    fn amt_01_valid_text_parses_to_exact_base_units() {
        let cases: &[(&str, u8, i128)] = &[
            ("0", 10, 0),
            ("10", 10, 100_000_000_000),
            ("10.5", 10, 105_000_000_000),
            ("15.000", 10, 150_000_000_000),
            ("0.0000000001", 10, 1),
            ("50", 6, 50_000_000),
            ("7", 0, 7),
        ];
        for &(text, decimals, units) in cases {
            assert_eq!(
                Amount::parse(text, d(decimals)).unwrap().units(),
                units,
                "{text} at {decimals} decimals"
            );
        }
    }

    #[test]
    fn amt_02_malformed_text_is_refused() {
        for text in [
            "", " 1", "1 ", "+1", "-1", "01", "00", ".5", "5.", "1.2.3", "1e5", "1E5", "1_000",
            "1,5", "0x10", "NaN", "inf", "١", "１",
        ] {
            assert!(
                matches!(Amount::parse(text, d(10)), Err(AmountError::Malformed(_))),
                "{text:?} should be malformed"
            );
        }
    }

    #[test]
    fn amt_03_over_precise_is_refused_never_rounded() {
        assert!(matches!(
            Amount::parse("0.00000000001", d(10)),
            Err(AmountError::OverPrecise { decimals: 10, .. })
        ));
        assert!(matches!(
            Amount::parse("1.0000001", d(6)),
            Err(AmountError::OverPrecise { decimals: 6, .. })
        ));
        assert!(matches!(
            Amount::parse("7.5", d(0)),
            Err(AmountError::OverPrecise { decimals: 0, .. })
        ));
    }

    #[test]
    fn amt_03_trailing_zeros_beyond_decimals_are_accepted() {
        assert_eq!(
            Amount::parse("1.000000000000000", d(6)).unwrap().units(),
            1_000_000
        );
        assert_eq!(Amount::parse("7.000", d(0)).unwrap().units(), 7);
    }

    #[test]
    fn amt_04_range_and_sign_are_enforced() {
        assert_eq!(
            Amount::parse(&"9".repeat(38), d(0)).unwrap().units(),
            MAX_UNITS
        );
        assert_eq!(
            Amount::parse(&"9".repeat(39), d(0)),
            Err(AmountError::OutOfRange)
        );
        // 10^28 whole units at 10 decimals is 10^38 base units: one too many.
        let too_big = format!("1{}", "0".repeat(28));
        assert_eq!(Amount::parse(&too_big, d(10)), Err(AmountError::OutOfRange));
        assert_eq!(Amount::from_units(-1), Err(AmountError::Negative));
        assert_eq!(
            Amount::from_units(MAX_UNITS + 1),
            Err(AmountError::OutOfRange)
        );
        assert_eq!(Decimals::new(19), Err(AmountError::TooManyDecimals(19)));
    }

    #[test]
    fn amt_04_arithmetic_never_goes_negative_or_overflows() {
        let one = Amount::from_units(1).unwrap();
        let max = Amount::from_units(MAX_UNITS).unwrap();
        assert_eq!(Amount::ZERO.checked_sub(one), Err(AmountError::Negative));
        assert_eq!(max.checked_add(one), Err(AmountError::OutOfRange));
        assert_eq!(one.checked_add(one).unwrap().units(), 2);
        assert_eq!(max.checked_sub(max).unwrap(), Amount::ZERO);
    }

    #[test]
    fn amt_05_renders_plain_and_daml_forms() {
        let cases: &[(i128, u8, &str, &str)] = &[
            (0, 10, "0", "0.0"),
            (100_000_000_000, 10, "10", "10.0"),
            (150_000_000_000, 10, "15", "15.0"),
            (105_000_000_000, 10, "10.5", "10.5"),
            (1_234_567_891, 10, "0.1234567891", "0.1234567891"),
            (1, 10, "0.0000000001", "0.0000000001"),
            (50_000_000, 6, "50", "50.0"),
            (1, 6, "0.000001", "0.000001"),
            (7, 0, "7", "7.0"),
        ];
        for &(units, decimals, plain, daml) in cases {
            let amount = Amount::from_units(units).unwrap();
            assert_eq!(amount.to_plain_string(d(decimals)), plain);
            assert_eq!(amount.to_daml_show(d(decimals)), daml);
        }
    }

    #[test]
    fn amt_08_a_payment_amount_must_be_above_zero() {
        assert_eq!(PositiveAmount::new(Amount::ZERO), Err(AmountError::Zero));
        let one = Amount::from_units(1).unwrap();
        assert_eq!(PositiveAmount::new(one).unwrap().get(), one);
    }
}
