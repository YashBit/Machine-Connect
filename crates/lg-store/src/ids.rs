//! Typed row ids. Every id is a UUIDv7 that Postgres makes; giving each table its own
//! type means an agent's id can never be passed where an intent's is expected.

use sqlx::types::Uuid;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub Uuid);
    )*};
}

ids! {
    /// An organisation (`organisations.id`).
    OrganisationId,
    /// An agent (`agents.id`).
    AgentId,
    /// An instrument (`instruments.id`).
    InstrumentId,
    /// A rail account (`rail_accounts.id`).
    RailAccountId,
    /// A delegation (`delegations.id`).
    DelegationId,
    /// A receiver on the allowlist (`receivers.id`).
    ReceiverId,
    /// A budget (`budgets.id`).
    BudgetId,
    /// An intent (`intents.id`).
    IntentId,
    /// A budget hold (`budget_holds.id`).
    HoldId,
    /// A submission, which is also a drain batch's id (`submissions.id`).
    SubmissionId,
    /// A background job (`jobs.id`).
    JobId,
    /// An API key (`api_keys.id`): never the key itself.
    ApiKeyId,
}
