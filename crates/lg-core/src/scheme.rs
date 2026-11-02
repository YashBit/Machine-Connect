//! The signing-scheme seam (BUILD_README §6, milestone 1).
//!
//! A signing scheme turns a payment into the exact bytes an agent signs and checks an
//! agent's signature over them. Canton v3 is the first; EIP-712 for Arc joins in v0.2.
//! Each scheme has its own payment, key and signature types, so the trait uses
//! associated types and static dispatch (decision D7). Code that serves several rails
//! picks a scheme by [`SchemeId`].

use thiserror::Error;

/// Which scheme an intent was signed under; stored with every intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SchemeId {
    /// C8's signed-batch v3 message (Canton).
    CantonV3,
}

impl SchemeId {
    /// The stable name used in the database and on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            SchemeId::CantonV3 => "canton_v3",
        }
    }
}

/// A signature that does not match its key and payment. Deliberately carries no
/// detail: a caller only needs to know the payment is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("signature does not verify")]
pub struct VerifyError;

/// One way of signing payments.
pub trait SigningScheme {
    /// The payment fields this scheme signs. Always valid once built.
    type Payment;
    /// How an agent's key is registered under this scheme.
    type AgentKey;
    /// How a signature travels under this scheme.
    type Signature;
    /// The scheme's identifier.
    const ID: SchemeId;

    /// The exact bytes the agent signs for this payment.
    fn signing_input(payment: &Self::Payment) -> Vec<u8>;

    /// Checks an agent's signature over this payment.
    fn verify(
        key: &Self::AgentKey,
        payment: &Self::Payment,
        signature: &Self::Signature,
    ) -> Result<(), VerifyError>;
}
