//! Registering, reading and revoking agents (milestone 7; BUILD_README §3.2, ADR 0010).
//!
//! **Registering** gives an agent's key the right to pay from the organisation's account,
//! within budgets and to approved receivers. The agent, its delegation, budgets and
//! receivers are written with the signing request, in one transaction, all waiting; the
//! organisation's one signature puts the delegation on the ledger, and only then can the
//! agent pay. One key has one live delegation: registering it again while the first is
//! live is a conflict, but a registration whose request expired is given up and replaced.
//!
//! **Revoking** stops the agent here at once, before anything is asked of the ledger:
//! admission refuses it from that moment, and the drain drops what it had waiting. The
//! authority on the ledger itself then needs the organisation's signature to go.

use std::collections::HashSet;

use lg_core::canton_v3::{AgentPublicKey, PartyId};
use lg_core::{Amount, Decimals};
use lg_rail::{Action, Authority, Proposal, RejectionKind};
use lg_store::agents::{self, Agent, AgentStatus, DelegationStatus, NewAgent};
use lg_store::budgets::{self, NewBudget};
use lg_store::ids::{AgentId, InstrumentId, OrganisationId, SubmissionId};
use lg_store::rail_accounts::{self, AccountStatus, RailAccount};
use lg_store::receivers::{self, Allowed, Receiver};
use lg_store::signing_requests::{self, Purpose, RequestStatus, SigningRequest};
use lg_store::submissions::{self, Advanced, Step};
use lg_store::{constraint, instruments};

use crate::grants::About;
use crate::keys;
use crate::onboarding::{
    CANTON, EXPIRED, Onboarding, db, ledger, organisation, owner, parse_id, store,
};
use crate::organisation_api::{
    AgentView, BudgetRequest, BudgetView, Caller, OrgError, ReceiverView, RegisterAgent,
};

/// The longest name an agent may have, in bytes, as the schema holds it.
const MAX_NAME_LEN: usize = 200;
/// The longest label a receiver may have.
const MAX_LABEL_LEN: usize = 64;
/// The most budgets, or receivers, one registration may carry.
const MAX_ENTRIES: usize = 100;
/// How long an agent's payments may stay valid when the organisation doesn't say.
const DEFAULT_EXPIRY_SECONDS: u32 = 300;
/// The longest the organisation may allow.
const MAX_EXPIRY_SECONDS: u32 = 3600;
/// How far back the duplicate check looks when the organisation doesn't say (D95).
const DEFAULT_DUPLICATE_WINDOW_SECONDS: u32 = 600;
/// The longest duplicate window: a day.
const MAX_DUPLICATE_WINDOW_SECONDS: u32 = 86_400;

/// A registration whose own fields are in order. The instruments still need looking up.
struct Checked {
    name: String,
    /// The agent's key in its one canonical form, so the same key always reads the same.
    agent_key: String,
    max_expiry_seconds: i32,
    receivers: Vec<Receiver>,
}

/// A budget in base units.
struct Limits {
    instrument: InstrumentId,
    per_payment: Amount,
    daily: Amount,
    max_fee: Amount,
    duplicate_window_seconds: i32,
}

impl<A: Authority> Onboarding<A> {
    pub(crate) async fn register(
        &self,
        caller: &Caller,
        request: RegisterAgent,
    ) -> Result<AgentView, OrgError> {
        let organisation = owner(caller)?;
        let checked = check(&request)?;
        let account = self.paying_account(organisation).await?;
        if let Some(own) = checked
            .receivers
            .iter()
            .find(|receiver| receiver.address == account.ledger_ref)
        {
            return Err(OrgError::Invalid(format!(
                "receiver {} is the organisation's own account",
                own.label
            )));
        }
        let limits = self.limits(&request.budgets).await?;
        self.retire_stalled_registration(organisation, &checked.agent_key)
            .await?;

        let registration_id =
            keys::registration_id().map_err(|e| OrgError::Internal(e.to_string()))?;
        let action = Action::RegisterAgent {
            name: checked.name.clone(),
            registration_id: registration_id.clone(),
            agent_key: checked.agent_key.clone(),
        };
        let (id, proposal) = self
            .prepare(&account, Purpose::RegisterAgent, &action)
            .await?;
        let proposal = proposal.map_err(ledger)?;
        let recorded = self
            .record_agent(&account, &checked, &limits, &registration_id, id, &proposal)
            .await;
        match recorded {
            Ok(agent) => self.agent_view(organisation, agent).await,
            Err(error) => {
                // Nothing was sent, and nothing of it is kept.
                self.abandon(organisation, id, "the agent could not be recorded")
                    .await?;
                Err(error)
            }
        }
    }

    /// The agent, its delegation, budgets and receivers, and the request to sign: all or
    /// nothing.
    async fn record_agent(
        &self,
        account: &RailAccount,
        checked: &Checked,
        limits: &[Limits],
        registration_id: &str,
        id: SubmissionId,
        proposal: &Proposal,
    ) -> Result<AgentId, OrgError> {
        let organisation = account.organisation;
        let mut tx = self.pool.begin().await.map_err(db)?;
        let new = NewAgent {
            organisation,
            name: &checked.name,
            max_expiry_seconds: checked.max_expiry_seconds,
            rail: CANTON,
            account: account.id,
            registration_id,
            provider: self.authority.provider(),
            agent_key: &checked.agent_key,
        };
        let agent = match agents::register(&mut tx, &new).await {
            Ok(agent) => agent,
            Err(error) if error.refused_by(constraint::DELEGATION_LIVE_KEY) => {
                return Err(conflict_key());
            }
            Err(error) => return Err(store(error)),
        };
        for budget in limits {
            budgets::create(
                &mut tx,
                &NewBudget {
                    organisation,
                    agent,
                    instrument: budget.instrument,
                    per_payment: budget.per_payment,
                    daily: budget.daily,
                    max_fee: budget.max_fee,
                    duplicate_window_seconds: budget.duplicate_window_seconds,
                },
            )
            .await
            .map_err(store)?;
        }
        for receiver in &checked.receivers {
            match receivers::allow(&mut tx, organisation, receiver)
                .await
                .map_err(store)?
            {
                Allowed::Done => {}
                Allowed::KnownAs(label) => {
                    return Err(OrgError::Conflict(format!(
                        "The address of {} is already approved as {label}.",
                        receiver.label
                    )));
                }
                Allowed::LabelTaken => {
                    return Err(OrgError::Conflict(format!(
                        "The label {} already names another address.",
                        receiver.label
                    )));
                }
            }
        }
        let about = About {
            organisation,
            account,
            agent: Some(agent),
            purpose: Purpose::RegisterAgent,
        };
        self.keep_request(&mut tx, id, &about, proposal).await?;
        tx.commit().await.map_err(db)?;
        Ok(agent)
    }

    pub(crate) async fn list_agents(&self, caller: &Caller) -> Result<Vec<AgentView>, OrgError> {
        let organisation = organisation(caller)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let agents = agents::list(&mut conn, organisation).await.map_err(store)?;
        drop(conn);
        let mut views = Vec::with_capacity(agents.len());
        for agent in agents {
            views.push(self.view_of_agent(organisation, agent).await?);
        }
        Ok(views)
    }

    pub(crate) async fn one_agent(&self, caller: &Caller, id: &str) -> Result<AgentView, OrgError> {
        let organisation = organisation(caller)?;
        let agent = self.agent_of(organisation, id).await?;
        if let Some(request) = self.open_request(organisation, &agent).await? {
            self.settle_request(&request).await?;
        }
        self.agent_view(organisation, agent.id).await
    }

    pub(crate) async fn revoke(&self, caller: &Caller, id: &str) -> Result<AgentView, OrgError> {
        let organisation = organisation(caller)?;
        let agent = self.agent_of(organisation, id).await?.id;
        // First of all, it stops: whatever the ledger says next, it can't pay from here on.
        let mut tx = self.pool.begin().await.map_err(db)?;
        agents::revoke(&mut tx, organisation, agent)
            .await
            .map_err(store)?;
        tx.commit().await.map_err(db)?;

        self.end_registration(organisation, agent).await?;
        let stopped = self.agent_of(organisation, id).await?;
        if stopped.delegation_status == DelegationStatus::Active {
            self.ask_to_revoke(organisation, &stopped).await?;
        }
        self.agent_view(organisation, agent).await
    }

    /// For a revoked agent whose delegation never reached the ledger: gives up its
    /// registration if nobody signed it, or finds out how the signed one ended.
    async fn end_registration(
        &self,
        organisation: OrganisationId,
        id: AgentId,
    ) -> Result<(), OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let agent = agents::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        if agent.delegation_status != DelegationStatus::Prepared {
            return Ok(());
        }
        let request =
            signing_requests::latest_for_agent(&mut conn, organisation, id, Purpose::RegisterAgent)
                .await
                .map_err(store)?;
        drop(conn);
        let Some(request) = request else {
            return Err(OrgError::Internal(
                "an agent without its registration's request".to_owned(),
            ));
        };
        if !self.give_up(organisation, &request, REVOKED).await? {
            // It was signed: the ledger decides whether there is anything to take back.
            let mut conn = self.pool.acquire().await.map_err(db)?;
            let request = signing_requests::get(&mut conn, organisation, request.id)
                .await
                .map_err(store)?
                .ok_or(OrgError::NotFound)?;
            drop(conn);
            self.settle_request(&request).await?;
        }
        Ok(())
    }

    /// Ends a registration nobody signed, with its agent. `false`: it was signed, and
    /// nothing changed.
    async fn give_up(
        &self,
        organisation: OrganisationId,
        request: &SigningRequest,
        why: &str,
    ) -> Result<bool, OrgError> {
        let Some(agent) = request.agent else {
            return Err(OrgError::Internal(
                "a registration's request without its agent".to_owned(),
            ));
        };
        let mut tx = self.pool.begin().await.map_err(db)?;
        let given_up = submissions::advance(
            &mut tx,
            organisation,
            request.id,
            Step::Abandoned,
            Some(why),
        )
        .await
        .map_err(store)?;
        if given_up != Advanced::Moved {
            return Ok(false);
        }
        agents::revoke(&mut tx, organisation, agent)
            .await
            .map_err(store)?;
        agents::archive_delegation(&mut tx, organisation, agent)
            .await
            .map_err(store)?;
        tx.commit().await.map_err(db)?;
        Ok(true)
    }

    /// The signing request that takes the agent's delegation off the ledger: the one
    /// already waiting or on its way, or a new one.
    async fn ask_to_revoke(
        &self,
        organisation: OrganisationId,
        agent: &Agent,
    ) -> Result<(), OrgError> {
        if let Some(request) = self.open_request(organisation, agent).await? {
            self.settle_request(&request).await?;
            let now = self.request_view(organisation, request.id).await?;
            if !matches!(now.status, RequestStatus::Expired | RequestStatus::Failed) {
                return Ok(());
            }
        }
        let account = self.account_of(organisation, agent.account).await?;
        let action = Action::RevokeAgent {
            name: agent.name.clone(),
            registration_id: agent.registration_id.clone(),
        };
        let (id, proposal) = self
            .prepare(&account, Purpose::RevokeAgent, &action)
            .await?;
        let mut tx = self.pool.begin().await.map_err(db)?;
        match proposal {
            Ok(proposal) => {
                let about = About {
                    organisation,
                    account: &account,
                    agent: Some(agent.id),
                    purpose: Purpose::RevokeAgent,
                };
                self.keep_request(&mut tx, id, &about, &proposal).await?;
            }
            // The ledger has no such delegation any more: nothing is left to take back.
            Err(error) if error.rejection_kind() == Some(RejectionKind::NotFound) => {
                agents::archive_delegation(&mut tx, organisation, agent.id)
                    .await
                    .map_err(store)?;
            }
            // The agent is stopped here; asking again gets the ledger's part.
            Err(error) => return Err(ledger(error)),
        }
        tx.commit().await.map_err(db)
    }

    pub(crate) async fn agent_budgets(
        &self,
        caller: &Caller,
        id: &str,
    ) -> Result<Vec<BudgetView>, OrgError> {
        let organisation = organisation(caller)?;
        let agent = self.agent_of(organisation, id).await?.id;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        budgets::of_agent(&mut conn, organisation, agent)
            .await
            .map_err(store)?
            .into_iter()
            .map(|budget| {
                let decimals = Decimals::new(budget.decimals)
                    .map_err(|e| OrgError::Internal(format!("instrument decimals: {e}")))?;
                let left = budget.daily.checked_sub(budget.used).unwrap_or_default();
                Ok(BudgetView {
                    instrument: budget.symbol,
                    per_payment: budget.per_payment.to_plain_string(decimals),
                    daily: budget.daily.to_plain_string(decimals),
                    max_fee: budget.max_fee.to_plain_string(decimals),
                    used_last_24h: budget.used.to_plain_string(decimals),
                    left_now: left.to_plain_string(decimals),
                })
            })
            .collect()
    }

    pub(crate) async fn allowlist(&self, caller: &Caller) -> Result<Vec<ReceiverView>, OrgError> {
        let organisation = organisation(caller)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        Ok(receivers::list(&mut conn, organisation)
            .await
            .map_err(store)?
            .into_iter()
            .map(|receiver| ReceiverView {
                label: receiver.label,
                rail: receiver.rail,
                address: receiver.address,
            })
            .collect())
    }

    /// The organisation's account on Canton, if agents can pay from it.
    async fn paying_account(&self, organisation: OrganisationId) -> Result<RailAccount, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        rail_accounts::live(&mut conn, organisation, CANTON)
            .await
            .map_err(store)?
            .filter(|account| account.status == AccountStatus::Active)
            .ok_or_else(|| {
                OrgError::Conflict(
                    "This organisation has no active canton account: open one first.".to_owned(),
                )
            })
    }

    /// The budgets in base units, each on an instrument we list.
    async fn limits(&self, budgets: &[BudgetRequest]) -> Result<Vec<Limits>, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let mut limits = Vec::with_capacity(budgets.len());
        for budget in budgets {
            let listed = instruments::by_symbol(&mut conn, &budget.instrument)
                .await
                .map_err(store)?
                .ok_or_else(|| {
                    OrgError::Invalid(format!("no instrument {} here", budget.instrument))
                })?;
            limits.push(read_limits(budget, listed.id, listed.decimals)?);
        }
        Ok(limits)
    }

    /// Before a new registration: a key with a live delegation is a conflict, unless its
    /// registration expired unsigned, which is given up so a new one can start.
    async fn retire_stalled_registration(
        &self,
        organisation: OrganisationId,
        agent_key: &str,
    ) -> Result<(), OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let Some(agent) = agents::live_by_key(&mut conn, organisation, CANTON, agent_key)
            .await
            .map_err(store)?
        else {
            return Ok(());
        };
        let request = signing_requests::latest_for_agent(
            &mut conn,
            organisation,
            agent.id,
            Purpose::RegisterAgent,
        )
        .await
        .map_err(store)?;
        drop(conn);
        match request {
            Some(request)
                if request.status == RequestStatus::Expired
                    && self.give_up(organisation, &request, EXPIRED).await? =>
            {
                Ok(())
            }
            _ => Err(conflict_key()),
        }
    }

    async fn agent_of(&self, organisation: OrganisationId, id: &str) -> Result<Agent, OrgError> {
        let id = parse_id(id).map(AgentId).ok_or(OrgError::NotFound)?;
        let mut conn = self.pool.acquire().await.map_err(db)?;
        agents::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)
    }

    /// The request the agent's delegation is about now: its registration's while it isn't
    /// on the ledger, its revocation's once the agent is revoked.
    async fn open_request(
        &self,
        organisation: OrganisationId,
        agent: &Agent,
    ) -> Result<Option<SigningRequest>, OrgError> {
        let purpose = match (agent.delegation_status, agent.status) {
            (DelegationStatus::Prepared, _) => Purpose::RegisterAgent,
            (DelegationStatus::Active, AgentStatus::Revoked) => Purpose::RevokeAgent,
            _ => return Ok(None),
        };
        let mut conn = self.pool.acquire().await.map_err(db)?;
        signing_requests::latest_for_agent(&mut conn, organisation, agent.id, purpose)
            .await
            .map_err(store)
    }

    async fn agent_view(
        &self,
        organisation: OrganisationId,
        id: AgentId,
    ) -> Result<AgentView, OrgError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let agent = agents::get(&mut conn, organisation, id)
            .await
            .map_err(store)?
            .ok_or(OrgError::NotFound)?;
        drop(conn);
        self.view_of_agent(organisation, agent).await
    }

    async fn view_of_agent(
        &self,
        organisation: OrganisationId,
        agent: Agent,
    ) -> Result<AgentView, OrgError> {
        let waiting = Self::waiting(self.open_request(organisation, &agent).await?);
        Ok(AgentView {
            agent_id: agent.id.0.to_string(),
            name: agent.name,
            rail: agent.rail,
            status: agent.status,
            registration_id: agent.registration_id,
            signing_request: waiting,
        })
    }
}

/// How a registration that was revoked before anyone signed it is recorded.
const REVOKED: &str = r#"{"failure": "revoked before it was signed"}"#;

fn conflict_key() -> OrgError {
    OrgError::Conflict("This agent already has a live delegation on canton.".to_owned())
}

/// Checks everything about a registration that needs no database.
fn check(request: &RegisterAgent) -> Result<Checked, OrgError> {
    let invalid = |what: String| Err(OrgError::Invalid(what));
    if request.rail != CANTON {
        return invalid("rail must be canton".to_owned());
    }
    let name = request.name.trim();
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return invalid(format!("name must be 1 to {MAX_NAME_LEN} bytes"));
    }
    // The name is part of the sentence the organisation reads before it signs.
    if name.chars().any(char::is_control) {
        return invalid("name may not contain control characters".to_owned());
    }
    let agent_key = AgentPublicKey::from_der_hex(&request.agent_public_key_der_hex)
        .map_err(|e| OrgError::Invalid(format!("agent_public_key_der_hex: {e}")))?
        .to_der_hex();
    let max_expiry_seconds = request.max_expiry_seconds.unwrap_or(DEFAULT_EXPIRY_SECONDS);
    if !(1..=MAX_EXPIRY_SECONDS).contains(&max_expiry_seconds) {
        return invalid(format!(
            "max_expiry_seconds must be 1 to {MAX_EXPIRY_SECONDS}"
        ));
    }
    if request.budgets.is_empty() || request.budgets.len() > MAX_ENTRIES {
        return invalid(format!("an agent needs 1 to {MAX_ENTRIES} budgets"));
    }
    let mut symbols = HashSet::new();
    if let Some(twice) = request
        .budgets
        .iter()
        .find(|budget| !symbols.insert(budget.instrument.as_str()))
    {
        return invalid(format!("two budgets for {}", twice.instrument));
    }
    if request.receivers.len() > MAX_ENTRIES {
        return invalid(format!("at most {MAX_ENTRIES} receivers"));
    }
    let mut receivers: Vec<Receiver> = Vec::with_capacity(request.receivers.len());
    for receiver in &request.receivers {
        if receiver.rail != CANTON {
            return invalid(format!("receiver {}: rail must be canton", receiver.label));
        }
        if !label_ok(&receiver.label) {
            return invalid(format!(
                "a receiver's label is 1 to {MAX_LABEL_LEN} of a-z, 0-9 and _"
            ));
        }
        PartyId::new(receiver.address.as_str())
            .map_err(|e| OrgError::Invalid(format!("receiver {}: {e}", receiver.label)))?;
        if receivers
            .iter()
            .any(|seen| seen.label == receiver.label || seen.address == receiver.address)
        {
            return invalid(format!("receiver {} is given twice", receiver.label));
        }
        receivers.push(Receiver {
            label: receiver.label.clone(),
            rail: receiver.rail.clone(),
            address: receiver.address.clone(),
        });
    }
    Ok(Checked {
        name: name.to_owned(),
        agent_key,
        max_expiry_seconds: i32::try_from(max_expiry_seconds)
            .map_err(|e| OrgError::Internal(e.to_string()))?,
        receivers,
    })
}

fn label_ok(label: &str) -> bool {
    (1..=MAX_LABEL_LEN).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// One budget in base units: above zero, a payment no more than the day.
fn read_limits(
    budget: &BudgetRequest,
    instrument: InstrumentId,
    decimals: u8,
) -> Result<Limits, OrgError> {
    let decimals = Decimals::new(decimals)
        .map_err(|e| OrgError::Internal(format!("instrument decimals: {e}")))?;
    let symbol = &budget.instrument;
    let amount = |what: &str, text: &str| {
        Amount::parse(text, decimals)
            .map_err(|e| OrgError::Invalid(format!("{symbol} {what}: {e}")))
    };
    let per_payment = amount("per_payment", &budget.per_payment)?;
    let daily = amount("daily", &budget.daily)?;
    let max_fee = amount("max_fee", &budget.max_fee)?;
    if per_payment.is_zero() {
        return Err(OrgError::Invalid(format!(
            "{symbol} per_payment must be above zero"
        )));
    }
    if daily < per_payment {
        return Err(OrgError::Invalid(format!(
            "{symbol} daily must be at least per_payment"
        )));
    }
    let window = budget
        .duplicate_window_seconds
        .unwrap_or(DEFAULT_DUPLICATE_WINDOW_SECONDS);
    if window > MAX_DUPLICATE_WINDOW_SECONDS {
        return Err(OrgError::Invalid(format!(
            "{symbol} duplicate_window_seconds must be 0 to {MAX_DUPLICATE_WINDOW_SECONDS}"
        )));
    }
    Ok(Limits {
        instrument,
        per_payment,
        daily,
        max_fee,
        duplicate_window_seconds: i32::try_from(window)
            .map_err(|e| OrgError::Internal(e.to_string()))?,
    })
}
