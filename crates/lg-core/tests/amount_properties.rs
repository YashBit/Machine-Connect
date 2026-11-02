//! Property tests for amounts (scenarios AMT-06, AMT-07): for every amount and every
//! number of decimals, rendering then parsing gives back the same amount, and parsing
//! never panics, whatever the input.

#![allow(clippy::unwrap_used, missing_docs)]

use lg_core::{Amount, Decimals, MAX_DECIMALS, MAX_UNITS};
use proptest::prelude::*;

proptest! {
    #[test]
    fn amt_06_plain_rendering_round_trips(units in 0i128..=MAX_UNITS, decimals in 0u8..=MAX_DECIMALS) {
        let d = Decimals::new(decimals).unwrap();
        let amount = Amount::from_units(units).unwrap();
        prop_assert_eq!(Amount::parse(&amount.to_plain_string(d), d).unwrap(), amount);
    }

    #[test]
    fn amt_06_daml_rendering_round_trips(units in 0i128..=MAX_UNITS, decimals in 0u8..=MAX_DECIMALS) {
        let d = Decimals::new(decimals).unwrap();
        let amount = Amount::from_units(units).unwrap();
        let shown = amount.to_daml_show(d);
        prop_assert!(shown.contains('.'));
        prop_assert_eq!(Amount::parse(&shown, d).unwrap(), amount);
    }

    #[test]
    fn amt_06_rendering_preserves_order(a in 0i128..=MAX_UNITS, b in 0i128..=MAX_UNITS) {
        let d = Decimals::DAML_DECIMAL;
        let (x, y) = (Amount::from_units(a).unwrap(), Amount::from_units(b).unwrap());
        let reparse = |s: String| Amount::parse(&s, d).unwrap();
        prop_assert_eq!(reparse(x.to_plain_string(d)).cmp(&reparse(y.to_plain_string(d))), a.cmp(&b));
    }

    #[test]
    fn amt_07_parse_never_panics(text in "\\PC{0,48}", decimals in 0u8..=MAX_DECIMALS) {
        let _ = Amount::parse(&text, Decimals::new(decimals).unwrap());
    }
}
