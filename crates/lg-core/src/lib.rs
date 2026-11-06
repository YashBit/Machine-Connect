//! lg-core: the pure domain every Liquid Gate crate shares.
//!
//! - [`amount`]: amounts as integer base units, with strict parsing and rendering.
//! - [`canton_v3`]: C8's signed-batch v3 message, its typed fields, keys and signatures.
//! - [`scheme`]: the [`SigningScheme`] seam a second rail's scheme plugs into.
//! - [`payment`]: what an agent is told about a payment: its id, status and reason.
//! - [`request_v1`]: the signature on an agent's requests that are not payments.
//!
//! No I/O, no clocks, no floats (enforced: `tools/archcheck/rules.toml`). Agent-side
//! signing exists only with the `signer` feature, which a backend build never enables.

pub mod amount;
pub mod canton_v3;
pub mod payment;
pub mod request_v1;
pub mod scheme;

pub use amount::{Amount, AmountError, Decimals, MAX_DECIMALS, MAX_UNITS, PositiveAmount};
pub use payment::{PaymentId, PaymentIdError, PaymentStatus, Reason};
pub use scheme::{SchemeId, SigningScheme, VerifyError};
