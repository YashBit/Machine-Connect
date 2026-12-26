//! What an organisation with an account signs: a prepared transaction (milestone 7;
//! ADR 0010, D75). Deposits, granting an agent and revoking one all go the same way:
//!
//! 1. The request's submission is recorded first (the prepare guard), because the ledger's
//!    prepared transaction covers its command id, which is the submission's.
//! 2. The ledger prepares the transaction. A failure ends the submission; nothing else was
//!    written.
//! 3. One transaction keeps what is to be signed, with whatever it is about (an agent).
//! 4. The organisation signs; [`crate::onboarding`] checks the signature, writes ahead and
//!    has the ledger execute exactly what was prepared.
//! 5. How it ended is recorded here. An unknown outcome is left `submitted`; the next read,
//!    or the worker, asks the ledger what became of the command, and sends the same signed
//!    transaction again only if the ledger has never seen it. The ledger runs a command
//!    once, so that can't grant twice.

use lg_rail::{Action, Authority, Committed, LedgerError, LedgerPosition, Outcome, Proposal};
use lg_store::ids::{AgentId, OrganisationId, RailAccountId, SubmissionId};
use lg_store::rail_accounts::{self, AccountStatus, RailAccount};
use lg_store::signing_requests::{self, NewSigningRequest, Purpose, RequestStatus, SigningRequest};
use lg_store::submissions::{self, Advanced, Start, Step};
use lg_store::{PgConnection, agents};

use crate::chore::{Chore, Progress};
use crate::onboarding::{
    Onboarding, command, db, ledger, owner, parse_id, proposal_of, store, stored_signature,
    view_of_request,
};
use crate::organisation_api::{Caller, OrgError, SigningRequestView};

/// What a request is about: whose account, and which agent if any.
pub(crate) struct About<'a> {
    pub organisation: OrganisationId,
    pub account: &'a RailAccount,
    pub agent: Option<AgentId>,
    pub purpose: Purpose,
}

impl<A: Authority> Onboarding<A> {
    /// Steps 1 and 2: the command, and what the ledger prepared for it.
    pub(crate) async fn prepare(
        &self,
        account: &RailAccount,
        purpose: Purpose,
        action: &Action,
    ) -> Result<(SubmissionId, Result<Proposal, LedgerError>), OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let id = submissions::create(
            &mut conn,
            account.organisation,
            purpose.as_str(),
            Start::Prepare,
            None,
        )
        .await
        .map_err(store)?;
        drop(conn);
        let proposal = self
            .authority
            .propose(&command(id), &account.ledger_ref, action)
            .await;
        if let Err(error) = &proposal {
            self.abandon(account.organisation, id, error.detail())
                .await?;
        }
        Ok((id, proposal))
    }

    /// Ends a submission nothing was sent for.
    pub(crate) async fn abandon(
        &self,
        organisation: OrganisationId,
        id: SubmissionId,
        why: &str,
    ) -> Result<(), OrgError> {
        let detail = serde_json::json!({ "failure": why }).to_string();
        let mut conn = self.pool.acquire().await.map_err(db)?;
        submissions::advance(&mut conn, organisation, id, Step::Abandoned, Some(&detail))
            .await
            .map_err(store)?;
        Ok(())
    }

    /// Step 3, inside the caller's transaction.
    pub(crate) async fn keep_request(
        &self,
        conn: &mut PgConnection,
        id: SubmissionId,
        about: &About<'_>,
        proposal: &Proposal,
    ) -> Result<(), OrgError> {
        signing_requests::record(
            conn,
            id,
            &NewSigningRequest {
                organisation: about.organisation,
                rail_account: about.account.id,
                agent: about.agent,
                purpose: about.purpose,
                party_id: &proposal.ledger_ref,
                summary: &proposal.summary,
                hash: &proposal.hash,
                content: &proposal.content,
                hashing_scheme_version: proposal.hashing_scheme.as_deref(),
                ttl: self.settings.request_ttl,
            },
        )
        .await
        .map_err(store)
    }

    /// Asks for the signature that lets deposits arrive on their own (ACC-03).
    pub(crate) async fn ask_for_deposits(
        &self,
        caller: &Caller,
        id: &str,
    ) -> Result<SigningRequestView, OrgError> {
        let organisation = owner(caller)?;
        let id = parse_id(id).map(RailAccountId).ok_or(OrgError::NotFound)?;
        let account = self.account_of(organisation, id).await?;
        if account.status != AccountStatus::Active {
            return Err(OrgError::Conflict("The account isn't active.".to_owned()));
        }
        if let Some(request) = self.deposits_request(&account).await? {
            self.settle_request(&request).await?;
        }
        if account.accepts_deposits || self.see_deposits(&account).await? {
            return Err(OrgError::Conflict(
                "Deposits are already accepted.".to_owned(),
            ));
        }
        match self.deposits_request(&account).await?.map(|r| r.status) {
            None | Some(RequestStatus::Expired | RequestStatus::Failed) => {}
            Some(RequestStatus::AwaitingSignature) => {
                return Err(OrgError::Conflict(
                    "A signing request for deposits is already waiting.".to_owned(),
                ));
            }
            Some(RequestStatus::Submitted | RequestStatus::Confirmed) => {
                return Err(OrgError::Conflict(
                    "Deposits are signed for already: waiting for the ledger to accept them."
                        .to_owned(),
                ));
            }
        }
        let (request, proposal) = self
            .prepare(&account, Purpose::AcceptDeposits, &Action::AcceptDeposits)
            .await?;
        let proposal = proposal.map_err(ledger)?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        let about = About {
            organisation,
            account: &account,
            agent: None,
            purpose: Purpose::AcceptDeposits,
        };
        self.keep_request(&mut tx, request, &about, &proposal)
            .await?;
        tx.commit().await.map_err(db)?;
        self.request_view(organisation, request).await
    }

    /// For an active account being read: finishes its deposits request if its outcome was
    /// unknown, and once it is signed, looks whether the provider has accepted it.
    pub(crate) async fn settle_deposits(&self, account: &RailAccount) -> Result<(), OrgError> {
        if account.accepts_deposits {
            return Ok(());
        }
        let Some(request) = self.deposits_request(account).await? else {
            return Ok(());
        };
        self.settle_request(&request).await?;
        if matches!(
            request.status,
            RequestStatus::Submitted | RequestStatus::Confirmed
        ) {
            self.see_deposits(account).await?;
        }
        Ok(())
    }

    /// Whether the ledger takes deposits for the account on their own; if so, that is
    /// remembered.
    async fn see_deposits(&self, account: &RailAccount) -> Result<bool, OrgError> {
        let accepts = self
            .authority
            .accepts_deposits(&account.ledger_ref)
            .await
            .map_err(ledger)?;
        if accepts {
            let mut conn = self.pool.acquire().await.map_err(db)?;
            rail_accounts::deposits_accepted(&mut conn, account.organisation, account.id)
                .await
                .map_err(store)?;
        }
        Ok(accepts)
    }

    async fn deposits_request(
        &self,
        account: &RailAccount,
    ) -> Result<Option<SigningRequest>, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        signing_requests::latest_for_account(
            &mut conn,
            account.organisation,
            account.id,
            Purpose::AcceptDeposits,
        )
        .await
        .map_err(store)
    }

    pub(crate) async fn account_of(
        &self,
        organisation: OrganisationId,
        id: RailAccountId,
    ) -> Result<RailAccount, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        rail_accounts::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)
    }

    /// Finishes a prepared transaction whose outcome was unknown, if no one else is on it.
    pub(crate) async fn settle_command(&self, request: &SigningRequest) -> Result<(), OrgError> {
        if request.status != RequestStatus::Submitted || !request.lease_free {
            return Ok(());
        }
        let Some(signature) = stored_signature(request) else {
            return Ok(());
        };
        let mut conn = self.pool.acquire().await.map_err(db)?;
        if !submissions::take_lease(&mut conn, request.organisation, request.id, self.lease())
            .await
            .map_err(store)?
        {
            return Ok(());
        }
        drop(conn);
        let id = command(request.id);
        let since = LedgerPosition(
            request
                .offset_lower_bound
                .and_then(|offset| u64::try_from(offset).ok())
                .unwrap_or(0),
        );
        let outcome = match self.authority.outcome(&id, &request.party_id, since).await {
            Ok(Outcome::Committed(committed)) => Ok(committed),
            Ok(Outcome::Rejected(error)) => Err(error),
            // Never seen: send the same signed transaction again; it can't run twice.
            Ok(Outcome::Unseen) => {
                self.authority
                    .execute(&id, &proposal_of(request), &signature)
                    .await
            }
            // We couldn't ask, which says nothing about the command.
            Err(_) => return Ok(()),
        };
        self.finish_command(request, outcome).await
    }

    /// Step 5: records how a prepared transaction ended, and what follows from it. An
    /// unknown outcome records nothing.
    pub(crate) async fn finish_command(
        &self,
        request: &SigningRequest,
        outcome: Result<Committed, LedgerError>,
    ) -> Result<(), OrgError> {
        let organisation = request.organisation;
        match outcome {
            Ok(committed) => {
                let confirmed = Step::Confirmed {
                    update_id: &committed.update_id,
                    completion_offset: committed
                        .position
                        .and_then(|position| i64::try_from(position.0).ok()),
                };
                let mut tx = self.pool.begin().await.map_err(db)?;
                let advanced =
                    submissions::advance(&mut tx, organisation, request.id, confirmed, None)
                        .await
                        .map_err(store)?;
                if advanced == Advanced::Moved {
                    match (request.purpose, request.agent) {
                        (Purpose::RegisterAgent, Some(agent)) => {
                            agents::activate(&mut tx, organisation, agent)
                                .await
                                .map_err(store)?;
                        }
                        (Purpose::RevokeAgent, Some(agent)) => {
                            agents::archive_delegation(&mut tx, organisation, agent)
                                .await
                                .map_err(store)?;
                        }
                        _ => {}
                    }
                }
                tx.commit().await.map_err(db)
            }
            Err(error) if error.nothing_happened() => {
                let detail = serde_json::json!({ "failure": error.detail() }).to_string();
                let mut tx = self.pool.begin().await.map_err(db)?;
                let advanced = submissions::advance(
                    &mut tx,
                    organisation,
                    request.id,
                    Step::Failed,
                    Some(&detail),
                )
                .await
                .map_err(store)?;
                if advanced == Advanced::Moved
                    && let (Purpose::RegisterAgent, Some(agent)) = (request.purpose, request.agent)
                {
                    // It never got its delegation, and never will: registering again
                    // makes a new agent.
                    agents::revoke(&mut tx, organisation, agent)
                        .await
                        .map_err(store)?;
                    agents::archive_delegation(&mut tx, organisation, agent)
                        .await
                        .map_err(store)?;
                }
                tx.commit().await.map_err(db)
            }
            Err(_) => Ok(()),
        }
    }

    /// The request, if it waits for a signature.
    pub(crate) fn waiting(request: Option<SigningRequest>) -> Option<SigningRequestView> {
        request
            .filter(|request| request.status == RequestStatus::AwaitingSignature)
            .map(view_of_request)
    }
}

/// The worker's part in the organisation's signed actions: finishing the ones whose sender
/// went away before the ledger answered, without waiting for someone to ask (D76).
pub struct SettleSigned<A>(pub Onboarding<A>);

impl<A: Authority> Chore for SettleSigned<A> {
    fn name(&self) -> &'static str {
        "settle-signed"
    }

    async fn run(&self) -> Result<Progress, String> {
        let mut progress = Progress::default();
        let mut conn = self.0.pool.acquire().await.map_err(|e| e.to_string())?;
        let unsettled = signing_requests::unsettled(&mut conn, 20)
            .await
            .map_err(|e| e.to_string())?;
        drop(conn);
        for (organisation, id) in unsettled {
            let mut conn = self.0.pool.acquire().await.map_err(|e| e.to_string())?;
            let request = signing_requests::get(&mut conn, organisation, id)
                .await
                .map_err(|e| e.to_string())?;
            drop(conn);
            let Some(request) = request else { continue };
            match self.0.settle_request(&request).await {
                Ok(()) => progress.done += 1,
                Err(error) => progress.trouble = Some(error.to_string()),
            }
        }
        Ok(progress)
    }
}
