//! Amounts cross the database as text. Postgres keeps them as NUMERIC(38,0), Rust as
//! `i128` base units, and sqlx's decimal types stop near 28 digits, so the queries cast
//! to and from text, and this module is the one place the two meet (rule 4: no floats).

use lg_core::Amount;

use crate::StoreError;

/// An amount as the text a query casts to NUMERIC: whole base units, no sign.
pub(crate) fn to_db(amount: Amount) -> String {
    amount.units().to_string()
}

/// Reads an amount back from a NUMERIC cast to text. Anything but whole, in-range base
/// units means the schema and the code disagree: a bug, never a value to round.
pub(crate) fn from_db(text: &str) -> Result<Amount, StoreError> {
    text.parse::<i128>()
        .ok()
        .and_then(|units| Amount::from_units(units).ok())
        .ok_or_else(|| StoreError::Other(format!("the database returned {text:?}, not an amount")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lg_core::MAX_UNITS;

    #[test]
    fn dbe_04_amounts_cross_the_database_as_exact_base_units_and_nothing_else() {
        for units in [0, 1, 500_000_000_000, MAX_UNITS] {
            let amount = Amount::from_units(units).unwrap_or_default();
            assert_eq!(from_db(&to_db(amount)), Ok(amount));
        }
        for bad in [
            "",
            "1.5",
            "-1",
            "1e3",
            " 1",
            "100000000000000000000000000000000000000",
        ] {
            assert!(matches!(from_db(bad), Err(StoreError::Other(_))), "{bad:?}");
        }
    }
}
