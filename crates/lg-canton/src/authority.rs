//! The Canton side of the organisation's signed actions (BUILD_README §3.2; ADR 0006,
//! ADR 0007, ADR 0010): opening an account as an external party, and the prepared
//! transactions it signs once it has one.
//!
//! Ported from wallet-backend's `common/services/ledger/ledger_api/onboarding.py`:
//!
//! - `generate_external_party_topology`: the ledger builds the party's topology for the
//!   organisation's Ed25519 key (DER SubjectPublicKeyInfo, threshold 1) and gives the
//!   multi-hash to sign.
//! - `allocate_external_party`: the signed topology goes back. A 409 (an identical
//!   allocation still in flight), or any failure, counts as success once the party is
//!   visible (`is_party_visible`), so allocating again is safe.
//! - `fingerprint_from_party_id` (`_util.py`): the signature names the key by the
//!   fingerprint at the end of the party id.
//!
//! What changed: a proposal whose party id doesn't end with the fingerprint the ledger
//! gives for the key is refused before anything is offered for signing (ACC-01); the
//! multi-hash is signed as wallet-backend's tests sign it, raw Ed25519 over its bytes.
//!
//! The prepared transactions (interactive submission) are ported from:
//!
//! - `ledger_api/client.py` (`prepare`, `execute_prepared_and_signed`) and
//!   `payload/execute_prepared.py`: the participant prepares one command as the party,
//!   and executes exactly those bytes with the party's signature.
//! - `tx_types/transfer/signed_batch_delegation.py`: granting an agent creates C8's
//!   `SignedTransferDelegation` (nonce 0), and revoking exercises its `Revoke` choice.
//! - `tx_types/setup/amulet_preapproval.py`: accepting deposits proposes a transfer
//!   preapproval, which the provider's validator then accepts and pays for.
//!
//! What changed: execution waits for the outcome (`executeAndWait`) instead of polling
//! for it, and the ledger refuses a repeat for an hour instead of two minutes, longer than
//! a submission can stay in doubt.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use lg_rail::{
    AccountRequest, Action, Authority, Call, Committed, LedgerError, Proposal, Rail, RejectionKind,
    RetryPolicy,
};
use serde_json::{Value, json};

use crate::client::{Request, Sleeper, TokenSource, Transport};
use crate::ledger::{Canton, Wanted, unreadable};
use crate::rail::{DELEGATION, SUBMIT_TIMEOUT, deduplication};

/// How a raw Ed25519 signature is described to the ledger.
pub const SIGNATURE_FORMAT: &str = "SIGNATURE_FORMAT_RAW";
/// The organisation's signing algorithm.
pub const SIGNING_ALGORITHM: &str = "SIGNING_ALGORITHM_SPEC_ED25519";
const KEY_FORMAT: &str = "CRYPTO_KEY_FORMAT_DER_X509_SUBJECT_PUBLIC_KEY_INFO";
const KEY_SPEC: &str = "SIGNING_KEY_SPEC_EC_CURVE25519";
const GENERATE_TOPOLOGY: &str = "/v2/parties/external/generate-topology";
const ALLOCATE: &str = "/v2/parties/external/allocate";
const PREPARE: &str = "/v2/interactive-submission/prepare";
const EXECUTE_AND_WAIT: &str = "/v2/interactive-submission/executeAndWait";
const REVOKE: &str = "SignedTransferDelegation_Revoke";
/// Splice's request for a preapproval, which the provider's validator accepts.
const PREAPPROVAL_PROPOSAL: &str =
    "#splice-wallet:Splice.Wallet.TransferPreapproval:TransferPreapprovalProposal";
/// Splice's preapproval: direct transfers to its receiver need no signature.
const PREAPPROVAL: &str = "#splice-amulet:Splice.AmuletRules:TransferPreapproval";

/// The key's fingerprint at the end of a party id (`hint::fingerprint`).
pub fn fingerprint_from_party_id(party_id: &str) -> Option<&str> {
    let (_, fingerprint) = party_id.rsplit_once("::")?;
    (!fingerprint.is_empty()).then_some(fingerprint)
}

impl<T, A, S> Authority for Canton<T, A, S>
where
    T: Transport + 'static,
    A: TokenSource + 'static,
    S: Sleeper + 'static,
{
    async fn propose_account(&self, request: &AccountRequest) -> Result<Proposal, LedgerError> {
        let body = json!({
            "synchronizer": self.synchronizer,
            "partyHint": request.hint,
            "publicKey": {
                "format": KEY_FORMAT,
                "keyData": BASE64.encode(request.key.to_spki_der()),
                "keySpec": KEY_SPEC,
            },
            "localParticipantObservationOnly": false,
            "confirmationThreshold": 1,
        });
        // Generating changes nothing on the ledger, so it is safe to retry.
        let answer = self
            .client
            .json(
                &Request::post(GENERATE_TOPOLOGY, body),
                Call::prepare(),
                &self.retries,
            )
            .await?;
        read_proposal(&answer)
    }

    async fn open_account(
        &self,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> Result<(), LedgerError> {
        let Some(fingerprint) = fingerprint_from_party_id(&proposal.ledger_ref) else {
            return Err(LedgerError::rejected(
                RejectionKind::InvalidRequest,
                format!("{} is not a party id", proposal.ledger_ref),
            ));
        };
        let transactions: Vec<Value> = proposal
            .content
            .iter()
            .map(|transaction| json!({ "transaction": transaction }))
            .collect();
        let body = json!({
            "synchronizer": self.synchronizer,
            "onboardingTransactions": transactions,
            "multiHashSignatures": [{
                "format": SIGNATURE_FORMAT,
                "signature": BASE64.encode(signature),
                "signedBy": fingerprint,
                "signingAlgorithmSpec": SIGNING_ALGORITHM,
            }],
            // Required by the API; empty means the default identity provider.
            "identityProviderId": "",
        });
        // Allocating the same signed topology again can't make a second party, so
        // retries are safe, conflicts included (wallet-backend: retry_on_conflict).
        let call = Call::deduplicated_write().retrying_conflicts();
        match self
            .client
            .json(&Request::post(ALLOCATE, body), call, &self.retries)
            .await
        {
            Ok(_) => Ok(()),
            // A 409 for an allocation still in flight, or an answer lost on the way:
            // success if the party is there (wallet-backend's idempotency guard).
            Err(error) => match self.account_exists(&proposal.ledger_ref).await {
                Ok(true) => Ok(()),
                _ => Err(error),
            },
        }
    }

    async fn account_exists(&self, ledger_ref: &str) -> Result<bool, LedgerError> {
        let request = Request::get(format!("/v2/parties/{ledger_ref}"));
        match self
            .client
            .json(&request, Call::read(), &self.retries)
            .await
        {
            Ok(answer) => Ok(answer["partyDetails"]
                .as_array()
                .is_some_and(|parties| parties.iter().any(|p| p["party"] == ledger_ref))),
            Err(error) if error.rejection_kind() == Some(RejectionKind::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn provider(&self) -> &str {
        &self.parties.provider
    }

    async fn propose(
        &self,
        command: &str,
        account: &str,
        action: &Action,
    ) -> Result<Proposal, LedgerError> {
        let provider = &self.parties.provider;
        let (ledger_command, summary) = match action {
            Action::AcceptDeposits => (
                json!({"CreateCommand": {
                    "templateId": PREAPPROVAL_PROPOSAL,
                    "createArguments": {
                        "receiver": account,
                        "provider": provider,
                        "expectedDso": self.parties.dso,
                    },
                }}),
                "Let Canton Coin arrive in your account without a signature for each deposit \
                 (a transfer preapproval)."
                    .to_owned(),
            ),
            Action::RegisterAgent {
                name,
                registration_id,
                agent_key,
            } => (
                json!({"CreateCommand": {
                    "templateId": DELEGATION,
                    "createArguments": {
                        "user": account,
                        "provider": provider,
                        "publicKey": agent_key,
                        "registrationId": registration_id,
                        "nonce": "0",
                    },
                }}),
                format!("Let the agent {name} pay from your account with its own key."),
            ),
            Action::RevokeAgent {
                name,
                registration_id,
            } => {
                // The contract changes with every payment, so it is read now.
                let delegation = self
                    .delegation(account, registration_id)
                    .await?
                    .ok_or_else(|| {
                        LedgerError::rejected(
                            RejectionKind::NotFound,
                            format!("no delegation {registration_id} on the ledger"),
                        )
                    })?;
                (
                    json!({"ExerciseCommand": {
                        "templateId": DELEGATION,
                        "contractId": delegation.contract.as_str(),
                        "choice": REVOKE,
                        "choiceArgument": {},
                    }}),
                    format!("Remove the agent {name}'s authority on the ledger."),
                )
            }
        };
        let body = json!({
            "userId": self.parties.user_id,
            "commandId": command,
            "synchronizerId": self.synchronizer,
            "actAs": [account],
            "readAs": [account],
            "disclosedContracts": [],
            "packageIdSelectionPreference": [],
            "verboseHashing": false,
            "commands": [ledger_command],
        });
        // Preparing changes nothing on the ledger, so it is safe to retry.
        let answer = self
            .client
            .json(
                &Request::post(PREPARE, body),
                Call::prepare(),
                &self.retries,
            )
            .await?;
        read_prepared(&answer, account, summary)
    }

    async fn execute(
        &self,
        command: &str,
        proposal: &Proposal,
        signature: &[u8; 64],
    ) -> Result<Committed, LedgerError> {
        let (Some(fingerprint), Some(scheme), [prepared]) = (
            fingerprint_from_party_id(&proposal.ledger_ref),
            proposal.hashing_scheme.as_deref(),
            proposal.content.as_slice(),
        ) else {
            return Err(LedgerError::rejected(
                RejectionKind::InvalidRequest,
                "not a prepared transaction by a party",
            ));
        };
        let body = json!({
            "userId": self.parties.user_id,
            // Names this attempt in the ledger's own logs. What stops a repeat is the
            // command id, which is inside the prepared transaction.
            "submissionId": command,
            "preparedTransaction": prepared,
            "hashingSchemeVersion": scheme,
            "deduplicationPeriod": deduplication(),
            "partySignatures": {"signatures": [{
                "party": proposal.ledger_ref,
                "signatures": [{
                    "format": SIGNATURE_FORMAT,
                    "signature": BASE64.encode(signature),
                    "signedBy": fingerprint,
                    "signingAlgorithmSpec": SIGNING_ALGORITHM,
                }],
            }]},
        });
        let request = Request::post(EXECUTE_AND_WAIT, body).with_timeout(SUBMIT_TIMEOUT);
        // Once: after an unknown outcome the ledger says what became of it, not a repeat.
        let answer = self
            .client
            .json(&request, Call::deduplicated_write(), &RetryPolicy::ONCE)
            .await?;
        Self::read_committed(&answer)
    }

    async fn accepts_deposits(&self, account: &str) -> Result<bool, LedgerError> {
        let found = self
            .active_contracts(account, Wanted::Template(PREAPPROVAL))
            .await?;
        Ok(found.iter().any(|created| {
            created["createArgument"]["receiver"] == account
                && created["createArgument"]["dso"] == self.parties.dso.as_str()
        }))
    }
}

/// The proposal in prepare's answer: the transaction, its hash, and how it was hashed.
fn read_prepared(answer: &Value, account: &str, summary: String) -> Result<Proposal, LedgerError> {
    let text = |field: &'static str| -> Result<&str, LedgerError> {
        answer[field]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| unreadable("prepare", field))
    };
    let hash = BASE64
        .decode(text("preparedTransactionHash")?)
        .map_err(|_| unreadable("prepare", "preparedTransactionHash"))?;
    Ok(Proposal {
        ledger_ref: account.to_owned(),
        hash,
        content: vec![text("preparedTransaction")?.to_owned()],
        hashing_scheme: Some(text("hashingSchemeVersion")?.to_owned()),
        summary,
    })
}

/// The proposal in generate-topology's answer, refused unless the party id ends with the
/// key's fingerprint (ACC-01).
fn read_proposal(answer: &Value) -> Result<Proposal, LedgerError> {
    let text = |field: &'static str| -> Result<String, LedgerError> {
        answer[field]
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| unreadable("topology", field))
    };
    let party_id = text("partyId")?;
    let fingerprint = text("publicKeyFingerprint")?;
    let multi_hash = text("multiHash")?;
    let content: Vec<String> = answer["topologyTransactions"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        })
        .filter(|items| !items.is_empty())
        .ok_or_else(|| unreadable("topology", "topologyTransactions"))?;
    if fingerprint_from_party_id(&party_id) != Some(fingerprint.as_str()) {
        return Err(LedgerError::rejected(
            RejectionKind::LedgerRule,
            format!("party id {party_id} doesn't end with the key's fingerprint {fingerprint}"),
        ));
    }
    let hash = BASE64
        .decode(&multi_hash)
        .map_err(|_| unreadable("topology", "multiHash"))?;
    Ok(Proposal {
        summary: format!("Create the Canton party {party_id}, controlled only by your key."),
        ledger_ref: party_id,
        hash,
        content,
        hashing_scheme: None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn acc_01_the_fingerprint_is_whatever_follows_the_last_double_colon() {
        assert_eq!(fingerprint_from_party_id("lg-1a::1220ab"), Some("1220ab"));
        assert_eq!(fingerprint_from_party_id("a::b::1220ab"), Some("1220ab"));
        assert_eq!(fingerprint_from_party_id("no-separator"), None);
        assert_eq!(fingerprint_from_party_id("hint::"), None);
    }

    #[test]
    fn acc_01_a_party_not_bound_to_the_keys_fingerprint_is_never_proposed() {
        let answer = json!({
            "partyId": "lg-1a::1220bb",
            "publicKeyFingerprint": "1220aa",
            "topologyTransactions": ["dG9w"],
            "multiHash": "EiCq",
        });
        let refused = read_proposal(&answer).unwrap_err();
        assert_eq!(refused.rejection_kind(), Some(RejectionKind::LedgerRule));

        let bound = json!({
            "partyId": "lg-1a::1220aa",
            "publicKeyFingerprint": "1220aa",
            "topologyTransactions": ["dG9w"],
            "multiHash": "EiCq",
        });
        let proposal = read_proposal(&bound).unwrap();
        assert_eq!(proposal.ledger_ref, "lg-1a::1220aa");
        assert_eq!(proposal.hash, vec![0x12, 0x20, 0xaa]);
        assert_eq!(proposal.content, vec!["dG9w".to_owned()]);

        for missing in [
            "partyId",
            "publicKeyFingerprint",
            "multiHash",
            "topologyTransactions",
        ] {
            let mut broken = bound.clone();
            broken.as_object_mut().unwrap().remove(missing);
            assert!(read_proposal(&broken).is_err(), "{missing}");
        }
    }
}
