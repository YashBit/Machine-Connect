//! Submissions: every write Liquid Gate sends to a ledger, and every move it makes
//! (BUILD_README §3.1, §3.2, §3.4, §4; decision D36). Canton only until milestone 12:
//! the Arc columns stay unused.
//!
//! A submission's id is its command id, and for a drain batch also the fencing token.
//! `status` is where it is now; the trigger `submissions_history` copies every move,
//! with its `detail`, into the append-only `transaction_log`.
//!
//! Ported from wallet-backend's `transaction_log.py`:
//!
//! - **The prepare guard** (`assert_prepare_allowed`, `record_prepare`): a command is
//!   prepared at most once, and never once it is in flight or confirmed. Here it is the
//!   compare-and-set of [`Step::Prepared`], which only moves from `prepare_allowed`; no
//!   advisory lock is needed, because one row is one command. Changed: a failed command
//!   stays failed, and a retry is a new submission with a new command id.
//! - **The write-ahead** (`record_submitted_preflight` and the offset lower bound of
//!   migration 0011): the offset bound is recorded before the command is sent, in the
//!   same move into `preflight`. A drain batch is created there ([`Start::Drain`]); an
//!   organisation-signed command gets there by [`Step::Executing`], which also checks
//!   that what the organisation signed is what was prepared (the hash, decision D53).
//! - **A confirmation can beat the submit response** (`record_submitted` writes nothing
//!   once confirmed): [`Step::Submitted`] only moves from `preflight`, so a late
//!   response finds the submission [`Advanced::Elsewhere`] and changes nothing.
//! - **Confirmed once** (`record_confirmed`): a second [`Step::Confirmed`] changes
//!   nothing. Changed: wallet-backend shifted timestamps (`submitted + 1 s`) to keep its
//!   events in order; here the log is chained by `from_status`, and [`history`] reads
//!   it in that order, never by time.
//! - **The reconcile lookup** (`get_stale_pending_for_reconcile`,
//!   `verify_still_pending`): [`take_in_flight`] hands each submission sent but not
//!   settled, whose lease ran out, to one reconciler at a time.
//!
//! A lease shares out work; it isn't what keeps a submission correct. The steps don't
//! check it: the command id stops the ledger running a command twice, and each step's
//! compare-and-set stops two workers recording different outcomes.

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{OrganisationId, SubmissionId};
use crate::lease::{Lease, millis};

/// Where a Canton submission is (BUILD_README §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// An organisation-signed command, before the ledger prepares it.
    PrepareAllowed,
    /// Prepared: waiting for the organisation's signature.
    PrepareRecorded,
    /// The offset bound is recorded; the command is about to be sent (the write-ahead).
    Preflight,
    /// The ledger accepted it; its outcome isn't known yet.
    Submitted,
    /// It committed.
    Confirmed,
    /// It never ran: refused, or given up before it was sent.
    Failed,
}

impl Status {
    /// The status as the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::PrepareAllowed => "prepare_allowed",
            Status::PrepareRecorded => "prepare_recorded",
            Status::Preflight => "preflight",
            Status::Submitted => "submitted",
            Status::Confirmed => "confirmed",
            Status::Failed => "failed",
        }
    }

    fn from_db(text: &str) -> Result<Self, StoreError> {
        Ok(match text {
            "prepare_allowed" => Status::PrepareAllowed,
            "prepare_recorded" => Status::PrepareRecorded,
            "preflight" => Status::Preflight,
            "submitted" => Status::Submitted,
            "confirmed" => Status::Confirmed,
            "failed" => Status::Failed,
            other => {
                return Err(StoreError::Other(format!(
                    "{other:?} is not a Canton submission status"
                )));
            }
        })
    }
}

/// How a submission starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start<'a> {
    /// An organisation-signed command (BUILD_README §3.2): `prepare_allowed`, before the
    /// ledger prepares it.
    Prepare,
    /// A drain batch (A3.1), which needs no organisation's signature: `preflight`, its
    /// offset bound recorded (the write-ahead) and leased to the drain that made it.
    Drain {
        /// The ledger's offset before the batch is sent; reconcile reads completions from
        /// here.
        offset_lower_bound: i64,
        /// The drain holding the batch.
        lease: Lease<'a>,
    },
}

/// One step of a submission. Each moves only from the states it expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// `prepare_allowed → prepare_recorded`: the ledger prepared the transaction. The
    /// prepare guard: a submission is prepared once.
    Prepared {
        /// Hash of the prepared transaction the organisation will sign.
        prepared_hash: &'a [u8],
    },
    /// `prepare_recorded → preflight`: the organisation signed what was prepared, and the
    /// offset bound is recorded before the command is sent (the write-ahead). Moves only
    /// if `prepared_hash` matches the hash recorded at [`Step::Prepared`].
    Executing {
        /// Hash of the transaction the organisation signed.
        prepared_hash: &'a [u8],
        /// The ledger's offset before the command is sent.
        offset_lower_bound: i64,
        /// Who sends it.
        lease: Lease<'a>,
    },
    /// `preflight → submitted`: the ledger accepted the command.
    Submitted {
        /// The ledger's update id, if its answer gave one.
        update_id: Option<&'a str>,
    },
    /// `preflight | submitted → confirmed`: the command committed.
    Confirmed {
        /// The ledger's update id.
        update_id: &'a str,
        /// The offset its completion was read at, if the rail gave one.
        completion_offset: Option<i64>,
    },
    /// `preflight | submitted → confirmed`, by the ledger's state instead of a completion:
    /// a party that is visible, or a batch whose nonces the ledger has passed. There is no
    /// update id or completion offset to record.
    Observed,
    /// `prepare_allowed | prepare_recorded → failed`: given up before it was sent. Unlike
    /// [`Step::Failed`] it never touches a command that is on its way to the ledger, so
    /// giving up can race a signature safely.
    Abandoned,
    /// Any state not yet final `→ failed`: refused by the ledger.
    Failed,
}

/// What [`advance`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advanced {
    /// The submission moved.
    Moved,
    /// The submission isn't where this step expects it: it already moved on, or the step
    /// came too early. Nothing changed. Where it is now:
    Elsewhere(Status),
    /// [`Step::Executing`] with a transaction other than the one prepared. Nothing
    /// changed.
    OtherTransaction,
    /// No such submission for this organisation.
    Missing,
}

/// A submission sent but not settled, now leased to a reconciler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlight {
    /// The submission, and the command id to look for on the ledger.
    pub id: SubmissionId,
    /// Its organisation.
    pub organisation: OrganisationId,
    /// What it does, such as `drain` or `allocate_party`.
    pub kind: String,
    /// `preflight` or `submitted`.
    pub status: Status,
    /// Where on the ledger to start reading completions.
    pub offset_lower_bound: i64,
    /// The ledger's update id, if the submit answer gave one.
    pub update_id: Option<String>,
    /// How long ago it was made, in seconds, by the database's clock.
    pub age_seconds: i64,
}

/// One move from a submission's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    /// Where it came from; `None` for the first move, its creation.
    pub from: Option<Status>,
    /// Where it went.
    pub to: Status,
    /// The detail recorded with the move, as JSON text.
    pub detail_json: Option<String>,
}

/// Creates a Canton submission. `detail_json` is recorded with its first move.
pub async fn create(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    kind: &str,
    start: Start<'_>,
    detail_json: Option<&str>,
) -> Result<SubmissionId, StoreError> {
    let id = match start {
        Start::Prepare => {
            sqlx::query_scalar!(
                "INSERT INTO submissions (organisation_id, rail, kind, status, detail)
                 VALUES ($1, 'canton', $2, 'prepare_allowed', $3::text::jsonb)
                 RETURNING id",
                organisation.0,
                kind,
                detail_json,
            )
            .fetch_one(conn)
            .await?
        }
        Start::Drain {
            offset_lower_bound,
            lease,
        } => {
            sqlx::query_scalar!(
                "INSERT INTO submissions (organisation_id, rail, kind, status, detail,
                                          offset_lower_bound, lease_owner, lease_until)
                 VALUES ($1, 'canton', $2, 'preflight', $3::text::jsonb, $4, $5,
                         now() + $6::bigint * interval '1 millisecond')
                 RETURNING id",
                organisation.0,
                kind,
                detail_json,
                offset_lower_bound,
                lease.owner,
                millis(lease.ttl),
            )
            .fetch_one(conn)
            .await?
        }
    };
    Ok(SubmissionId(id))
}

/// Takes one step, if the submission is where the step expects it (compare-and-set).
/// `detail_json` is recorded with the move. A final step (`confirmed`, `failed`) also
/// ends the lease.
pub async fn advance(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
    step: Step<'_>,
    detail_json: Option<&str>,
) -> Result<Advanced, StoreError> {
    let moved = match step {
        Step::Prepared { prepared_hash } => sqlx::query!(
            "UPDATE submissions
             SET status = 'prepare_recorded', prepared_hash = $3, detail = $4::text::jsonb
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status = 'prepare_allowed'",
            organisation.0,
            id.0,
            prepared_hash,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Executing {
            prepared_hash,
            offset_lower_bound,
            lease,
        } => sqlx::query!(
            "UPDATE submissions
             SET status = 'preflight', offset_lower_bound = $4, detail = $5::text::jsonb,
                 lease_owner = $6, lease_until = now() + $7::bigint * interval '1 millisecond'
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status = 'prepare_recorded' AND prepared_hash = $3",
            organisation.0,
            id.0,
            prepared_hash,
            offset_lower_bound,
            detail_json,
            lease.owner,
            millis(lease.ttl),
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Submitted { update_id } => sqlx::query!(
            "UPDATE submissions
             SET status = 'submitted', update_id = COALESCE($3, update_id),
                 detail = $4::text::jsonb
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status = 'preflight'",
            organisation.0,
            id.0,
            update_id,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Confirmed {
            update_id,
            completion_offset,
        } => sqlx::query!(
            "UPDATE submissions
             SET status = 'confirmed', update_id = $3, completion_offset = $4,
                 detail = $5::text::jsonb, lease_owner = NULL, lease_until = NULL
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status IN ('preflight', 'submitted')",
            organisation.0,
            id.0,
            update_id,
            completion_offset,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Observed => sqlx::query!(
            "UPDATE submissions
             SET status = 'confirmed', detail = $3::text::jsonb,
                 lease_owner = NULL, lease_until = NULL
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status IN ('preflight', 'submitted')",
            organisation.0,
            id.0,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Abandoned => sqlx::query!(
            "UPDATE submissions
             SET status = 'failed', detail = $3::text::jsonb,
                 lease_owner = NULL, lease_until = NULL
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status IN ('prepare_allowed', 'prepare_recorded')",
            organisation.0,
            id.0,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),

        Step::Failed => sqlx::query!(
            "UPDATE submissions
             SET status = 'failed', detail = $3::text::jsonb,
                 lease_owner = NULL, lease_until = NULL
             WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'
               AND status IN ('prepare_allowed', 'prepare_recorded', 'preflight', 'submitted')",
            organisation.0,
            id.0,
            detail_json,
        )
        .execute(&mut *conn)
        .await?
        .rows_affected(),
    };
    if moved == 1 {
        return Ok(Advanced::Moved);
    }

    // It didn't move: say where it is, so the caller can tell "already done" from "too
    // early" from "the wrong transaction".
    let now = sqlx::query!(
        "SELECT status, prepared_hash FROM submissions
         WHERE organisation_id = $1 AND id = $2 AND rail = 'canton'",
        organisation.0,
        id.0,
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(now) = now else {
        return Ok(Advanced::Missing);
    };
    let status = Status::from_db(&now.status)?;
    if let Step::Executing { prepared_hash, .. } = step
        && status == Status::PrepareRecorded
        && now.prepared_hash.as_deref() != Some(prepared_hash)
    {
        return Ok(Advanced::OtherTransaction);
    }
    Ok(Advanced::Elsewhere(status))
}

/// Takes up to `limit` submissions of `kind` that were sent but haven't settled (`preflight` or
/// `submitted`) and whose lease ran out, or never had one, leasing each to
/// `lease.owner` (A4). A submission another reconciler is taking at the same moment is
/// skipped, never taken twice.
pub async fn take_in_flight(
    conn: &mut PgConnection,
    kind: &str,
    lease: Lease<'_>,
    limit: i64,
) -> Result<Vec<InFlight>, StoreError> {
    let rows = sqlx::query!(
        r#"WITH stale AS (
               SELECT id FROM submissions
               WHERE rail = 'canton'
                 AND kind = $4
                 AND status IN ('preflight', 'submitted')
                 AND (lease_until IS NULL OR lease_until < now())
               ORDER BY lease_until NULLS FIRST, id
               LIMIT $3
               FOR UPDATE SKIP LOCKED
           )
           UPDATE submissions AS s
           SET lease_owner = $1, lease_until = now() + $2::bigint * interval '1 millisecond'
           FROM stale
           WHERE s.id = stale.id
           RETURNING s.id AS "id!", s.organisation_id AS "organisation_id!", s.kind AS "kind!",
                     s.status AS "status!", s.offset_lower_bound AS "offset_lower_bound!",
                     s.update_id AS "update_id?",
                     (extract(epoch FROM now() - s.created_at))::bigint AS "age_seconds!""#,
        lease.owner,
        millis(lease.ttl),
        limit,
        kind,
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(InFlight {
                id: SubmissionId(row.id),
                organisation: OrganisationId(row.organisation_id),
                kind: row.kind,
                status: Status::from_db(&row.status)?,
                offset_lower_bound: row.offset_lower_bound,
                update_id: row.update_id,
                age_seconds: row.age_seconds,
            })
        })
        .collect()
}

/// Takes the lease on one submission still in flight, if no one holds it now (its lease
/// ran out, or it never had one): for finishing a submission whose sender may have died.
/// `false`: someone holds it, or it has settled, and nothing changed.
pub async fn take_lease(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
    lease: Lease<'_>,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE submissions
         SET lease_owner = $3, lease_until = now() + $4::bigint * interval '1 millisecond'
         WHERE organisation_id = $1 AND id = $2
           AND status IN ('preflight', 'submitted')
           AND (lease_until IS NULL OR lease_until < now())",
        organisation.0,
        id.0,
        lease.owner,
        millis(lease.ttl),
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Extends the lease on a submission still in flight. `false`: `lease.owner` doesn't
/// hold it (another worker took it over, or it has settled), and nothing changed.
pub async fn renew_lease(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
    lease: Lease<'_>,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE submissions
         SET lease_until = now() + $4::bigint * interval '1 millisecond'
         WHERE organisation_id = $1 AND id = $2 AND lease_owner = $3
           AND status IN ('preflight', 'submitted')",
        organisation.0,
        id.0,
        lease.owner,
        millis(lease.ttl),
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Every move of a submission, first to last, following the chain of `from_status`
/// (D36), never timestamps. Empty when the organisation has no such submission. A log
/// that isn't one unbroken chain is an error.
pub async fn history(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
) -> Result<Vec<Move>, StoreError> {
    // A state machine has no cycles, so a chain is at most one move per status; the
    // step limit only guards against a corrupted log.
    let rows = sqlx::query!(
        r#"WITH RECURSIVE chain AS (
               SELECT l.from_status, l.to_status, l.detail, 1 AS step
               FROM transaction_log AS l
               WHERE l.organisation_id = $1 AND l.submission_id = $2
                 AND l.from_status IS NULL
             UNION ALL
               SELECT l.from_status, l.to_status, l.detail, c.step + 1
               FROM chain AS c
               JOIN transaction_log AS l
                 ON l.organisation_id = $1 AND l.submission_id = $2
                AND l.from_status = c.to_status
               WHERE c.step < 32
           )
           SELECT from_status AS "from_status?", to_status AS "to_status!",
                  detail::text AS "detail?",
                  (SELECT count(*) FROM transaction_log
                   WHERE organisation_id = $1 AND submission_id = $2) AS "logged!"
           FROM chain
           ORDER BY step"#,
        organisation.0,
        id.0,
    )
    .fetch_all(conn)
    .await?;

    let logged = rows.first().map_or(0, |row| row.logged);
    if i64::try_from(rows.len()).ok() != Some(logged) {
        return Err(StoreError::Other(format!(
            "the log of submission {} is not one chain: {} of {logged} moves follow on",
            id.0,
            rows.len()
        )));
    }
    rows.into_iter()
        .map(|row| {
            Ok(Move {
                from: row
                    .from_status
                    .as_deref()
                    .map(Status::from_db)
                    .transpose()?,
                to: Status::from_db(&row.to_status)?,
                detail_json: row.detail,
            })
        })
        .collect()
}
