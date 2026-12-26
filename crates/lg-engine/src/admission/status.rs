//! The agent's other two questions, and [`Admission`] as the engine behind the agent's
//! HTTP routes (milestone 8, card D; ADR 0008, D93 and D97).
//!
//! - **`fee_quote`**: the fee legs a payment must sign now: the quote from settings, the
//!   same one admission checks payments against (D93). A rail we don't serve has none.
//! - **`payment_status`**: a payment as it stands, for the agent that made it. The
//!   request authenticates itself with `lg/request/v1`: the signature with the
//!   delegation's key, a timestamp within [`REQUEST_WINDOW_SECONDS`] of the database's
//!   clock, and a nonce used once. Anything else is unauthenticated and spends no nonce.
//!   A revoked agent may still ask: knowing what happened to its payments can't spend
//!   anything.

use std::future::Future;

use lg_core::canton_v3::{AgentPublicKey, AgentSignature};
use lg_core::request_v1::{self, RequestFields};
use lg_core::{PaymentId, Reason};
use lg_rail::Rail;
use lg_store::admission as reads;
use lg_store::{decisions, request_nonces};

use super::admit::{Admission, CANTON, answer_from, db, internal, refused, store};
use crate::agent_api::{
    AgentApi, AgentRequest, EngineError, FeeLeg, PaymentAnswer, SubmittedPayment,
};

/// How far an agent request's timestamp may be from the database's clock, either way
/// (D97): five minutes, as long as a payment stays valid by default.
pub const REQUEST_WINDOW_SECONDS: i64 = 300;

impl<R: Rail> Admission<R> {
    /// A payment's status, for the agent that made it (`GET /v1/payments/{id}`). A
    /// payment id this agent never sent answers `refused` with `not_received`, even when
    /// another agent used it.
    pub async fn payment_status(
        &self,
        caller: AgentRequest,
        payment_id: PaymentId,
    ) -> Result<PaymentAnswer, EngineError> {
        // A GET has no body; the signature covers its empty hash.
        let fields = RequestFields::new(
            &caller.registration_id,
            caller.timestamp,
            &caller.nonce,
            &caller.method,
            &caller.path,
            b"",
        )
        .map_err(|_| EngineError::Unauthenticated)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let delegation = reads::delegation(&mut conn, CANTON, &caller.registration_id)
            .await
            .map_err(store)?
            .ok_or(EngineError::Unauthenticated)?;
        let signature = AgentSignature::from_der_hex(&caller.signature)
            .map_err(|_| EngineError::Unauthenticated)?;
        let key = AgentPublicKey::from_der_hex(&delegation.agent_key)
            .map_err(|error| internal(format!("a stored agent key: {error}")))?;
        request_v1::verify(&fields, &key, &signature).map_err(|_| EngineError::Unauthenticated)?;

        // Only now, with the agent proven, is its nonce spent.
        let timestamp =
            i64::try_from(caller.timestamp).map_err(|_| EngineError::Unauthenticated)?;
        let fresh = request_nonces::spend(
            &mut conn,
            delegation.organisation,
            delegation.agent,
            fields.nonce(),
            timestamp,
            REQUEST_WINDOW_SECONDS,
        )
        .await
        .map_err(store)?;
        if !fresh {
            return Err(EngineError::Unauthenticated);
        }

        match decisions::find_payment(&mut conn, delegation.agent, payment_id.as_str())
            .await
            .map_err(store)?
        {
            Some(record) => answer_from(&record),
            None => Ok(refused(Reason::NotReceived, None)),
        }
    }
}

impl<R: Rail + 'static> AgentApi for Admission<R> {
    fn fee_quote(
        &self,
        rail: &str,
    ) -> impl Future<Output = Result<Vec<FeeLeg>, EngineError>> + Send {
        let legs = self.quote(rail).map(<[FeeLeg]>::to_vec).unwrap_or_default();
        std::future::ready(Ok(legs))
    }

    fn submit_payment(
        &self,
        payment: SubmittedPayment,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send {
        Admission::submit_payment(self, payment)
    }

    fn payment_status(
        &self,
        caller: AgentRequest,
        payment_id: PaymentId,
    ) -> impl Future<Output = Result<PaymentAnswer, EngineError>> + Send {
        Admission::payment_status(self, caller, payment_id)
    }
}
