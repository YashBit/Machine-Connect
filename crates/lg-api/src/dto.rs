//! The JSON bodies, exactly as on the wire. Unknown fields are refused, so a typo in
//! the SDK fails loudly instead of being ignored.

use lg_core::{PaymentId, Reason};
use lg_engine::agent_api::{CantonPayment, FeeLeg, PaymentAnswer, SubmittedPayment};
use serde::{Deserialize, Serialize};

/// `GET /v1/fees` query.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FeesQuery {
    pub(crate) rail: String,
}

/// One fee leg.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FeeBody {
    pub(crate) instrument_admin: String,
    pub(crate) instrument_id: String,
    pub(crate) amount: String,
}

impl From<FeeLeg> for FeeBody {
    fn from(leg: FeeLeg) -> Self {
        FeeBody {
            instrument_admin: leg.instrument_admin,
            instrument_id: leg.instrument_id,
            amount: leg.amount,
        }
    }
}

impl From<FeeBody> for FeeLeg {
    fn from(body: FeeBody) -> Self {
        FeeLeg {
            instrument_admin: body.instrument_admin,
            instrument_id: body.instrument_id,
            amount: body.amount,
        }
    }
}

/// `GET /v1/fees` answer.
#[derive(Debug, Serialize)]
pub(crate) struct FeesBody {
    pub(crate) rail: String,
    pub(crate) fees: Vec<FeeBody>,
}

/// `POST /v1/payments` body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaymentRequest {
    pub(crate) payment_id: String,
    pub(crate) rail: String,
    pub(crate) payment: CantonPaymentBody,
    pub(crate) signature: String,
}

/// The signed fields of a Canton payment (the v3 canonical message).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CantonPaymentBody {
    pub(crate) sender: String,
    pub(crate) provider: String,
    pub(crate) registration_id: String,
    pub(crate) receiver: String,
    pub(crate) amount: String,
    pub(crate) instrument_admin: String,
    pub(crate) instrument_id: String,
    pub(crate) fees: Vec<FeeBody>,
    pub(crate) nonce: u64,
    pub(crate) expiry_micros: u64,
    pub(crate) memo: String,
}

impl PaymentRequest {
    /// The engine's view of this request, under its parsed id.
    pub(crate) fn into_submitted(self, payment_id: PaymentId) -> SubmittedPayment {
        let p = self.payment;
        SubmittedPayment {
            payment_id,
            rail: self.rail,
            payment: CantonPayment {
                sender: p.sender,
                provider: p.provider,
                registration_id: p.registration_id,
                receiver: p.receiver,
                amount: p.amount,
                instrument_admin: p.instrument_admin,
                instrument_id: p.instrument_id,
                fees: p.fees.into_iter().map(FeeLeg::from).collect(),
                nonce: p.nonce,
                expiry_micros: p.expiry_micros,
                memo: p.memo,
            },
            signature: self.signature,
        }
    }
}

/// Every answer about one payment.
#[derive(Debug, Serialize)]
pub(crate) struct PaymentBody {
    pub(crate) payment_id: String,
    pub(crate) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_nonce: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) receiver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) amount: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) memo: Option<String>,
}

impl PaymentBody {
    pub(crate) fn new(payment_id: &PaymentId, answer: PaymentAnswer) -> Self {
        let (receiver, amount, memo) = match answer.details {
            Some(details) => (
                Some(details.receiver),
                Some(details.amount),
                Some(details.memo),
            ),
            None => (None, None, None),
        };
        PaymentBody {
            payment_id: payment_id.as_str().to_owned(),
            status: answer.status.as_str(),
            reason: answer.reason.map(Reason::code),
            next_nonce: answer.next_nonce,
            receiver,
            amount,
            memo,
        }
    }
}

/// Every error that is not an answer about a payment.
#[derive(Debug, Serialize)]
pub(crate) struct ErrorBody {
    pub(crate) error: &'static str,
    pub(crate) detail: String,
}
