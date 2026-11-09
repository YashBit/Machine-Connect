//! Opening the organisation's account: the engine's side of milestone 6 (BUILD_README
//! §3.2; ADR 0006, ADR 0007).
//!
//! [`Onboarding`] implements [`OrganisationApi`] over the database and an [`Authority`].
//! Opening an account, ported from wallet-backend's onboarding (D71, D76):
//!
//! 1. The rail proposes the account for the organisation's key: what to sign, and its
//!    hash.
//! 2. One transaction records the account (`pending`), a submission prepared with the
//!    hash (the prepare guard, D59), and the signing request with everything to be signed.
//! 3. The organisation signs, outside Liquid Gate. The signature is checked with the
//!    account's key over the stored hash before anything is sent (D69).
//! 4. The write-ahead (D60): the ledger's position and the signature, in one
//!    transaction, moving the submission into `preflight`.
//! 5. The rail opens the account. Success: account `active`, request `confirmed`. A
//!    refusal: both `failed`, and a new account may be opened. An unknown outcome: left
//!    `submitted`; the next read finishes it: if the party is visible, done; if not, the
//!    stored signed topology goes again, which can't make a second party.
//!
//! No transaction is ever open across a ledger call (rule 2), and the database's clock
//! decides expiry and leases (rule 8).

use std::future::Future;
use std::time::Duration;

use lg_core::{OrganisationKey, signature_from_hex};
use lg_rail::{AccountRequest, Authority, LedgerError, Proposal, RejectionKind};
use lg_store::ids::{OrganisationId, RailAccountId, SubmissionId};
use lg_store::lease::Lease;
use lg_store::rail_accounts::{self, AccountStatus, RailAccount};
use lg_store::signing_requests::{self, NewSigningRequest, Purpose, RequestStatus, SigningRequest};
use lg_store::submissions::{self, Advanced, Status, Step};
use lg_store::{PgPool, StoreError, Uuid, api_keys, constraint};

use crate::keys::{self, Pepper};
use crate::organisation_api::{
    Caller, OpenAccount, OrgError, OrganisationApi, RailAccountView, Role, SigningContent,
    SigningRequestView,
};

/// The one rail in v0.1.
const CANTON: &str = "canton";
/// How an expired request is recorded when a new opening replaces it.
const EXPIRED: &str = r#"{"failure": "expired"}"#;

/// How long things may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// How long a signing request waits for its signature.
    pub request_ttl: Duration,
    /// How long a sender holds a submission before another may finish it.
    pub lease: Duration,
    /// This process's name, as a lease owner: 1 to 128 bytes.
    pub instance: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            request_ttl: Duration::from_secs(600),
            lease: Duration::from_secs(60),
            instance: "lg-api".to_owned(),
        }
    }
}

/// The organisation's use cases over the database and a rail.
pub struct Onboarding<A> {
    pool: PgPool,
    authority: A,
    pepper: Pepper,
    settings: Settings,
}

impl<A: Authority> Onboarding<A> {
    /// The use cases over `pool` and `authority`, checking API keys under `pepper`.
    pub fn new(pool: PgPool, authority: A, pepper: Pepper, settings: Settings) -> Self {
        Onboarding {
            pool,
            authority,
            pepper,
            settings,
        }
    }

    async fn who(&self, bearer: &str) -> Result<Caller, OrgError> {
        // Only API keys in v0.1; a person's token arrives with the website (D66, D78).
        if keys::mode_of(bearer).is_none() {
            return Err(OrgError::Unauthenticated);
        }
        let hmac = self
            .pepper
            .hmac(bearer)
            .map_err(|e| OrgError::Internal(e.to_string()))?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        match api_keys::find_live(&mut conn, &hmac).await.map_err(store)? {
            Some(key) => Ok(Caller {
                organisation_id: key.organisation.0.to_string(),
                role: Role::Owner,
            }),
            None => Err(OrgError::Unauthenticated),
        }
    }

    async fn open(
        &self,
        caller: &Caller,
        request: OpenAccount,
    ) -> Result<RailAccountView, OrgError> {
        let organisation = owner(caller)?;
        if request.rail != CANTON {
            return Err(OrgError::Invalid("rail must be canton".to_owned()));
        }
        let key = OrganisationKey::from_hex(&request.public_key_hex)
            .map_err(|e| OrgError::Invalid(e.to_string()))?;
        self.retire_stalled_opening(organisation).await?;

        let hint = keys::account_hint().map_err(|e| OrgError::Internal(e.to_string()))?;
        let proposal = self
            .authority
            .propose_account(&AccountRequest { hint, key })
            .await
            .map_err(ledger)?;

        let mut tx = self.pool.begin().await.map_err(db)?;
        let account = match rail_accounts::open(
            &mut tx,
            organisation,
            CANTON,
            &proposal.ledger_ref,
            key.as_bytes(),
        )
        .await
        {
            Ok(account) => account,
            Err(error) if error.refused_by(constraint::RAIL_ACCOUNT_LIVE) => {
                return Err(conflict_live());
            }
            Err(error) => return Err(store(error)),
        };
        let new = NewSigningRequest {
            organisation,
            rail_account: account,
            purpose: Purpose::OpenAccount,
            party_id: &proposal.ledger_ref,
            summary: &proposal.summary,
            hash: &proposal.hash,
            content: &proposal.content,
            hashing_scheme_version: None,
            ttl: self.settings.request_ttl,
        };
        signing_requests::create(&mut tx, &new)
            .await
            .map_err(store)?;
        tx.commit().await.map_err(db)?;
        self.account_view(organisation, account).await
    }

    async fn account(&self, caller: &Caller, id: &str) -> Result<RailAccountView, OrgError> {
        let organisation = organisation(caller)?;
        let id = parse_id(id).map(RailAccountId).ok_or(OrgError::NotFound)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let account = rail_accounts::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        drop(conn);
        if account.status == AccountStatus::Pending {
            self.settle_opening(organisation, &account).await?;
        }
        self.account_view(organisation, id).await
    }

    async fn request(&self, caller: &Caller, id: &str) -> Result<SigningRequestView, OrgError> {
        let organisation = organisation(caller)?;
        let id = parse_id(id).map(SubmissionId).ok_or(OrgError::NotFound)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let request = signing_requests::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        let unsettled =
            request.purpose == Purpose::OpenAccount && request.status == RequestStatus::Submitted;
        let account = if unsettled {
            rail_accounts::get(&mut conn, organisation, request.rail_account)
                .await
                .map_err(store)?
        } else {
            None
        };
        drop(conn);
        if let Some(account) = account {
            self.settle_opening(organisation, &account).await?;
        }
        self.request_view(organisation, id).await
    }

    async fn sign_request(
        &self,
        caller: &Caller,
        id: &str,
        signature_hex: &str,
    ) -> Result<SigningRequestView, OrgError> {
        let organisation = owner(caller)?;
        let id = parse_id(id).map(SubmissionId).ok_or(OrgError::NotFound)?;
        let signature =
            signature_from_hex(signature_hex).map_err(|e| OrgError::Invalid(e.to_string()))?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let request = signing_requests::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        drop(conn);
        match request.status {
            RequestStatus::AwaitingSignature => {}
            RequestStatus::Expired => {
                return Err(OrgError::Conflict(
                    "This request has expired: ask for a new one.".to_owned(),
                ));
            }
            _ => return Err(already_signed()),
        }
        if request.purpose != Purpose::OpenAccount {
            return Err(OrgError::Internal(format!(
                "{} arrives in milestone 7",
                request.purpose.as_str()
            )));
        }
        let key = request
            .public_key
            .as_deref()
            .ok_or_else(|| OrgError::Internal("the account has no key".to_owned()))
            .and_then(|bytes| {
                OrganisationKey::from_bytes(bytes).map_err(|e| OrgError::Internal(e.to_string()))
            })?;
        key.verify(&request.hash, &signature).map_err(|_| {
            OrgError::Invalid(
                "The signature doesn't verify against this request's hash and the account's key. \
                 Nothing was sent."
                    .to_owned(),
            )
        })?;

        // The write-ahead (D60): where the ledger is, and the signature, before anything
        // is sent.
        let position = self.authority.position().await.map_err(ledger)?;
        let offset = i64::try_from(position.0)
            .map_err(|_| OrgError::Internal("the ledger's offset is out of range".to_owned()))?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        if !signing_requests::record_signature(&mut tx, organisation, id, &signature)
            .await
            .map_err(store)?
        {
            return Err(already_signed());
        }
        let executing = Step::Executing {
            prepared_hash: &request.hash,
            offset_lower_bound: offset,
            lease: self.lease(),
        };
        if submissions::advance(&mut tx, organisation, id, executing, None)
            .await
            .map_err(store)?
            != Advanced::Moved
        {
            return Err(already_signed());
        }
        tx.commit().await.map_err(db)?;

        let outcome = self
            .authority
            .open_account(&proposal_of(&request), &signature)
            .await;
        self.finish_opening(organisation, request.rail_account, id, outcome)
            .await?;
        self.request_view(organisation, id).await
    }

    /// Before a new opening: an account still waiting for its signature or the ledger is a
    /// conflict; one whose request expired or failed is retired, so a new one can start.
    async fn retire_stalled_opening(&self, organisation: OrganisationId) -> Result<(), OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let Some(account) = rail_accounts::live(&mut conn, organisation, CANTON)
            .await
            .map_err(store)?
        else {
            return Ok(());
        };
        if account.status == AccountStatus::Active {
            return Err(conflict_live());
        }
        let request = signing_requests::latest_for_account(
            &mut conn,
            organisation,
            account.id,
            Purpose::OpenAccount,
        )
        .await
        .map_err(store)?;
        drop(conn);
        let status = request.as_ref().map(|request| request.status);
        if !matches!(
            status,
            None | Some(RequestStatus::Expired | RequestStatus::Failed)
        ) {
            return Err(OrgError::Conflict(
                "This organisation's canton account is still being opened: sign its request, \
                 or wait for the ledger."
                    .to_owned(),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        if let Some(request) = request.filter(|r| r.status == RequestStatus::Expired) {
            submissions::advance(
                &mut tx,
                organisation,
                request.id,
                Step::Failed,
                Some(EXPIRED),
            )
            .await
            .map_err(store)?;
        }
        rail_accounts::fail(&mut tx, organisation, account.id)
            .await
            .map_err(store)?;
        tx.commit().await.map_err(db)
    }

    /// Finishes an opening whose outcome was unknown, if no one else is on it (D76).
    async fn settle_opening(
        &self,
        organisation: OrganisationId,
        account: &RailAccount,
    ) -> Result<(), OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let Some(request) = signing_requests::latest_for_account(
            &mut conn,
            organisation,
            account.id,
            Purpose::OpenAccount,
        )
        .await
        .map_err(store)?
        else {
            return Ok(());
        };
        if request.status != RequestStatus::Submitted || !request.lease_free {
            return Ok(());
        }
        let Some(signature) = stored_signature(&request) else {
            return Ok(());
        };
        if !submissions::take_lease(&mut conn, organisation, request.id, self.lease())
            .await
            .map_err(store)?
        {
            return Ok(());
        }
        drop(conn);
        let outcome = match self.authority.account_exists(&request.party_id).await {
            Ok(true) => Ok(()),
            // Not there: send the same signed topology again; it can't make a second party.
            Ok(false) => {
                self.authority
                    .open_account(&proposal_of(&request), &signature)
                    .await
            }
            Err(error) => Err(error),
        };
        self.finish_opening(organisation, account.id, request.id, outcome)
            .await
    }

    /// Records how an opening ended. An unknown outcome records nothing: the next read
    /// finishes it.
    async fn finish_opening(
        &self,
        organisation: OrganisationId,
        account: RailAccountId,
        request: SubmissionId,
        outcome: Result<(), LedgerError>,
    ) -> Result<(), OrgError> {
        match outcome {
            Ok(()) => {
                let mut tx = self.pool.begin().await.map_err(db)?;
                let advanced =
                    submissions::advance(&mut tx, organisation, request, Step::Allocated, None)
                        .await
                        .map_err(store)?;
                if matches!(
                    advanced,
                    Advanced::Moved | Advanced::Elsewhere(Status::Confirmed)
                ) {
                    rail_accounts::activate(&mut tx, organisation, account)
                        .await
                        .map_err(store)?;
                }
                tx.commit().await.map_err(db)
            }
            Err(error) if error.nothing_happened() => {
                let detail = serde_json::json!({ "failure": error.detail() }).to_string();
                let mut tx = self.pool.begin().await.map_err(db)?;
                let advanced = submissions::advance(
                    &mut tx,
                    organisation,
                    request,
                    Step::Failed,
                    Some(&detail),
                )
                .await
                .map_err(store)?;
                if advanced == Advanced::Moved {
                    rail_accounts::fail(&mut tx, organisation, account)
                        .await
                        .map_err(store)?;
                }
                tx.commit().await.map_err(db)
            }
            Err(_) => Ok(()),
        }
    }

    async fn account_view(
        &self,
        organisation: OrganisationId,
        id: RailAccountId,
    ) -> Result<RailAccountView, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let account = rail_accounts::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        let waiting =
            signing_requests::latest_for_account(&mut conn, organisation, id, Purpose::OpenAccount)
                .await
                .map_err(store)?
                .filter(|request| request.status == RequestStatus::AwaitingSignature);
        Ok(RailAccountView {
            rail_account_id: id.0.to_string(),
            rail: account.rail,
            party_id: Some(account.ledger_ref),
            status: account.status,
            accepts_deposits: false,
            signing_request: waiting.map(view_of_request),
        })
    }

    async fn request_view(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
    ) -> Result<SigningRequestView, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        signing_requests::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .map(view_of_request)
            .ok_or(OrgError::NotFound)
    }

    fn lease(&self) -> Lease<'_> {
        Lease {
            owner: &self.settings.instance,
            ttl: self.settings.lease,
        }
    }
}

impl<A: Authority> OrganisationApi for Onboarding<A> {
    fn authenticate(&self, bearer: &str) -> impl Future<Output = Result<Caller, OrgError>> + Send {
        self.who(bearer)
    }

    fn open_account(
        &self,
        caller: &Caller,
        request: OpenAccount,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send {
        self.open(caller, request)
    }

    fn rail_account(
        &self,
        caller: &Caller,
        rail_account_id: &str,
    ) -> impl Future<Output = Result<RailAccountView, OrgError>> + Send {
        self.account(caller, rail_account_id)
    }

    fn signing_request(
        &self,
        caller: &Caller,
        signing_request_id: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send {
        self.request(caller, signing_request_id)
    }

    fn sign(
        &self,
        caller: &Caller,
        signing_request_id: &str,
        signature_hex: &str,
    ) -> impl Future<Output = Result<SigningRequestView, OrgError>> + Send {
        self.sign_request(caller, signing_request_id, signature_hex)
    }
}

/// The caller's organisation, whatever its role.
fn organisation(caller: &Caller) -> Result<OrganisationId, OrgError> {
    Uuid::parse_str(&caller.organisation_id)
        .map(OrganisationId)
        .map_err(|_| OrgError::Unauthenticated)
}

/// The caller's organisation, if the caller is an owner (D67).
fn owner(caller: &Caller) -> Result<OrganisationId, OrgError> {
    let organisation = organisation(caller)?;
    match caller.role {
        Role::Owner => Ok(organisation),
        Role::Member => Err(OrgError::Forbidden),
    }
}

fn parse_id(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text).ok()
}

fn conflict_live() -> OrgError {
    OrgError::Conflict("This organisation already has a live account on canton.".to_owned())
}

fn already_signed() -> OrgError {
    OrgError::Conflict("This request was already signed.".to_owned())
}

fn stored_signature(request: &SigningRequest) -> Option<[u8; 64]> {
    request.signature.as_deref()?.try_into().ok()
}

/// The proposal a stored request was made from: what goes to the ledger with the
/// signature, exactly as the organisation was shown it.
fn proposal_of(request: &SigningRequest) -> Proposal {
    Proposal {
        ledger_ref: request.party_id.clone(),
        hash: request.hash.clone(),
        content: request.content.clone(),
        summary: request.summary.clone(),
    }
}

fn view_of_request(request: SigningRequest) -> SigningRequestView {
    let failure = match request.status {
        RequestStatus::Failed => request.failure,
        _ => None,
    };
    let content = match request.hashing_scheme_version {
        None => SigningContent::Topology {
            transactions_b64: request.content,
        },
        Some(hashing_scheme_version) => SigningContent::PreparedTransaction {
            prepared_transaction_b64: request.content.into_iter().next().unwrap_or_default(),
            hashing_scheme_version,
        },
    };
    SigningRequestView {
        signing_request_id: request.id.0.to_string(),
        purpose: request.purpose,
        status: request.status,
        rail_account_id: request.rail_account.0.to_string(),
        party_id: request.party_id,
        agent_id: request.agent.map(|agent| agent.0.to_string()),
        summary: request.summary,
        hash_hex: hex::encode(&request.hash),
        content,
        expires_at: request.expires_at,
        failure,
    }
}

/// A database failure, as the organisation sees it: retry if the database was busy or
/// away; anything else is a bug.
fn store(error: StoreError) -> OrgError {
    match error {
        StoreError::Unavailable(detail) | StoreError::Retry(detail) => {
            OrgError::Unavailable(detail)
        }
        other => OrgError::Internal(other.to_string()),
    }
}

fn db<E: Into<StoreError>>(error: E) -> OrgError {
    store(error.into())
}

/// A ledger failure, as the organisation sees it: an unknown outcome, or a busy ledger,
/// is worth retrying; a definite refusal of what we asked is a bug or a configuration
/// problem.
fn ledger(error: LedgerError) -> OrgError {
    match error.rejection_kind() {
        None | Some(RejectionKind::Busy) => OrgError::Unavailable(error.detail().to_owned()),
        Some(_) => OrgError::Internal(error.detail().to_owned()),
    }
}
