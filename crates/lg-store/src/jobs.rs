//! Jobs: background steps that run once per request, however often they are asked for
//! or retried (BUILD_README §4). Ported from wallet-backend's
//! `registration_allocation_jobs` (migration 0029), now one table for every kind.
//!
//! - [`enqueue`] records a job once per kind and request hash. Asking again finds the
//!   first job (constraint `jobs_request`).
//! - [`take_due`] hands the due jobs of one kind to a worker: each job to one worker
//!   even when workers race (`FOR UPDATE SKIP LOCKED`), with a lease, counting the
//!   attempt.
//! - [`complete`], [`retry_later`] and [`fail`] end an attempt. Each moves the job only
//!   while the worker still holds it, matched by owner *and* attempt, so a worker whose
//!   lease was reclaimed can never touch the job again. A lost lease is `false`, not an
//!   error, as in [`crate::intents`].
//! - [`reclaim`] takes over jobs whose lease ran out (the worker crashed or stalled): a
//!   new owner takes the job and the attempt counts. A job with no attempts left fails
//!   as `lease_expired`, so a job that kills its worker can't loop forever.
//!
//! Changed from wallet-backend: a lease (owner and expiry) instead of `locked_at`;
//! reclaiming counts an attempt; the owner-and-attempt fence. Times are the database's
//! clock (rule 8): a worker passes durations ([`crate::lease`]), never timestamps.

use std::time::Duration;

use sqlx::PgConnection;

use crate::StoreError;
use crate::ids::{JobId, OrganisationId};
use crate::lease::{Lease, millis};

/// The longest error detail a job keeps, in bytes: the schema's CHECK on
/// `jobs.last_error_detail`, the same bound as a `LedgerError`'s detail.
pub const ERROR_DETAIL_MAX: usize = 2048;

/// The reason a job fails when its lease runs out on its last attempt.
pub const LEASE_EXPIRED: &str = "lease_expired";

/// A job to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewJob<'a> {
    /// The organisation the job is for.
    pub organisation: OrganisationId,
    /// What kind of step: `^[a-z_]{1,64}$`, such as `allocate_party`.
    pub kind: &'a str,
    /// SHA-256 of the request. Equal hashes are the same request, so the hash must cover
    /// everything that makes the request different, the organisation included.
    pub request_hash: [u8; 32],
    /// What the worker needs, as JSON text.
    pub payload_json: &'a str,
    /// How many attempts before the job fails, at least 1.
    pub max_attempts: i32,
}

/// What [`enqueue`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// Recorded as a new job.
    New(JobId),
    /// The same request again: here is the first job. Nothing was written.
    Repeat(JobId),
}

/// A job a worker holds, from [`take_due`] or [`reclaim`]. Pass it back to end the
/// attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenJob {
    /// The job.
    pub id: JobId,
    /// The organisation it is for.
    pub organisation: OrganisationId,
    /// Its kind.
    pub kind: String,
    /// What the worker needs, as JSON text.
    pub payload_json: String,
    /// This attempt's number, from 1. With the owner, it fences the job.
    pub attempt: i32,
    /// The attempts allowed in all.
    pub max_attempts: i32,
    /// Who holds it.
    pub owner: String,
}

/// Why an attempt failed, kept on the job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure<'a> {
    /// A reason code, `^[a-z_]{1,64}$`.
    pub reason: &'a str,
    /// What happened. Cut to [`ERROR_DETAIL_MAX`] bytes, on a character boundary.
    pub detail: &'a str,
}

/// What [`retry_later`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterFailure {
    /// The job runs again once its delay has passed.
    Retrying,
    /// That was the last attempt: the job failed.
    Failed,
    /// The worker no longer held the job. Nothing changed.
    LeaseLost,
}

/// What [`reclaim`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reclaimed {
    /// Jobs the caller now holds, each with one more attempt counted.
    pub taken: Vec<TakenJob>,
    /// Jobs that had no attempts left, now failed as [`LEASE_EXPIRED`].
    pub failed: Vec<JobId>,
}

/// Records a job, once per kind and request hash. A request hash already used by another
/// organisation is an error, never that organisation's job: the hash must cover the
/// organisation.
pub async fn enqueue(conn: &mut PgConnection, job: &NewJob<'_>) -> Result<Enqueued, StoreError> {
    let id = sqlx::query_scalar!(
        "INSERT INTO jobs (organisation_id, kind, request_hash, payload, max_attempts)
         VALUES ($1, $2, $3, $4::text::jsonb, $5)
         ON CONFLICT ON CONSTRAINT jobs_request DO NOTHING
         RETURNING id",
        job.organisation.0,
        job.kind,
        &job.request_hash[..],
        job.payload_json,
        job.max_attempts,
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = id {
        return Ok(Enqueued::New(JobId(id)));
    }

    let first = sqlx::query_scalar!(
        "SELECT id FROM jobs WHERE kind = $1 AND request_hash = $2 AND organisation_id = $3",
        job.kind,
        &job.request_hash[..],
        job.organisation.0,
    )
    .fetch_optional(&mut *conn)
    .await?;
    match first {
        Some(id) => Ok(Enqueued::Repeat(JobId(id))),
        None => Err(StoreError::Other(format!(
            "another organisation's {} job has this request hash: the hash must cover the organisation",
            job.kind
        ))),
    }
}

/// Takes up to `limit` due jobs of `kind` for `lease.owner`: pending, or retrying with
/// their delay passed, and with attempts left. Each becomes `processing` under the
/// lease, its attempt counted. Jobs another worker is taking at the same moment are
/// skipped, never taken twice.
pub async fn take_due(
    conn: &mut PgConnection,
    kind: &str,
    lease: Lease<'_>,
    limit: i64,
) -> Result<Vec<TakenJob>, StoreError> {
    let rows = sqlx::query!(
        r#"WITH due AS (
               SELECT id FROM jobs
               WHERE kind = $1
                 AND status IN ('pending', 'retrying')
                 AND next_attempt_at <= now()
                 AND attempts < max_attempts
               ORDER BY next_attempt_at, id
               LIMIT $4
               FOR UPDATE SKIP LOCKED
           )
           UPDATE jobs AS j
           SET status = 'processing',
               lease_owner = $2,
               lease_until = now() + $3::bigint * interval '1 millisecond',
               attempts = j.attempts + 1
           FROM due
           WHERE j.id = due.id
           RETURNING j.id AS "id!", j.organisation_id AS "organisation_id!", j.kind AS "kind!",
                     j.payload::text AS "payload!", j.attempts AS "attempts!",
                     j.max_attempts AS "max_attempts!""#,
        kind,
        lease.owner,
        millis(lease.ttl),
        limit,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| TakenJob {
            id: JobId(row.id),
            organisation: OrganisationId(row.organisation_id),
            kind: row.kind,
            payload_json: row.payload,
            attempt: row.attempts,
            max_attempts: row.max_attempts,
            owner: lease.owner.to_owned(),
        })
        .collect())
}

/// Marks the job done. `false`: the worker no longer held it, and nothing changed.
pub async fn complete(conn: &mut PgConnection, job: &TakenJob) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE jobs
         SET status = 'completed', lease_owner = NULL, lease_until = NULL, completed_at = now()
         WHERE id = $1 AND status = 'processing' AND lease_owner = $2 AND attempts = $3",
        job.id.0,
        job.owner,
        job.attempt,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Ends a failed attempt: the job runs again after `delay`, or fails if that was its
/// last attempt. The failure is kept on the job either way.
pub async fn retry_later(
    conn: &mut PgConnection,
    job: &TakenJob,
    delay: Duration,
    failure: &Failure<'_>,
) -> Result<AfterFailure, StoreError> {
    let status = sqlx::query_scalar!(
        "UPDATE jobs
         SET status = CASE WHEN attempts < max_attempts THEN 'retrying' ELSE 'failed' END,
             next_attempt_at = CASE WHEN attempts < max_attempts
                                    THEN now() + $4::bigint * interval '1 millisecond'
                                    ELSE next_attempt_at END,
             completed_at = CASE WHEN attempts < max_attempts THEN NULL ELSE now() END,
             lease_owner = NULL,
             lease_until = NULL,
             last_error_reason = $5,
             last_error_detail = $6
         WHERE id = $1 AND status = 'processing' AND lease_owner = $2 AND attempts = $3
         RETURNING status",
        job.id.0,
        job.owner,
        job.attempt,
        millis(delay),
        failure.reason,
        bounded(failure.detail),
    )
    .fetch_optional(conn)
    .await?;
    match status.as_deref() {
        None => Ok(AfterFailure::LeaseLost),
        Some("retrying") => Ok(AfterFailure::Retrying),
        Some("failed") => Ok(AfterFailure::Failed),
        Some(other) => Err(StoreError::Other(format!("a retried job became {other:?}"))),
    }
}

/// Fails the job now, whatever attempts it has left: for a failure no retry can fix.
/// `false`: the worker no longer held it, and nothing changed.
pub async fn fail(
    conn: &mut PgConnection,
    job: &TakenJob,
    failure: &Failure<'_>,
) -> Result<bool, StoreError> {
    let done = sqlx::query!(
        "UPDATE jobs
         SET status = 'failed', lease_owner = NULL, lease_until = NULL, completed_at = now(),
             last_error_reason = $4, last_error_detail = $5
         WHERE id = $1 AND status = 'processing' AND lease_owner = $2 AND attempts = $3",
        job.id.0,
        job.owner,
        job.attempt,
        failure.reason,
        bounded(failure.detail),
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Takes over up to `limit` jobs of `kind` whose lease ran out. A job with attempts
/// left goes to `lease.owner`, its attempt counted, and the old holder is fenced off. A
/// job with none left fails as [`LEASE_EXPIRED`]. Live leases are never taken.
pub async fn reclaim(
    conn: &mut PgConnection,
    kind: &str,
    lease: Lease<'_>,
    limit: i64,
) -> Result<Reclaimed, StoreError> {
    let rows = sqlx::query!(
        r#"WITH stale AS (
               SELECT id FROM jobs
               WHERE kind = $1 AND status = 'processing' AND lease_until < now()
               ORDER BY lease_until, id
               LIMIT $4
               FOR UPDATE SKIP LOCKED
           )
           UPDATE jobs AS j
           SET status = CASE WHEN j.attempts < j.max_attempts
                             THEN 'processing' ELSE 'failed' END,
               lease_owner = CASE WHEN j.attempts < j.max_attempts THEN $2::text END,
               lease_until = CASE WHEN j.attempts < j.max_attempts
                                  THEN now() + $3::bigint * interval '1 millisecond' END,
               attempts = CASE WHEN j.attempts < j.max_attempts
                               THEN j.attempts + 1 ELSE j.attempts END,
               completed_at = CASE WHEN j.attempts < j.max_attempts THEN NULL ELSE now() END,
               last_error_reason = CASE WHEN j.attempts < j.max_attempts
                                        THEN j.last_error_reason ELSE $5 END
           FROM stale
           WHERE j.id = stale.id
           RETURNING j.id AS "id!", j.organisation_id AS "organisation_id!", j.kind AS "kind!",
                     j.payload::text AS "payload!", j.attempts AS "attempts!",
                     j.max_attempts AS "max_attempts!", j.status AS "status!""#,
        kind,
        lease.owner,
        millis(lease.ttl),
        limit,
        LEASE_EXPIRED,
    )
    .fetch_all(conn)
    .await?;

    let mut reclaimed = Reclaimed {
        taken: Vec::new(),
        failed: Vec::new(),
    };
    for row in rows {
        match row.status.as_str() {
            "processing" => reclaimed.taken.push(TakenJob {
                id: JobId(row.id),
                organisation: OrganisationId(row.organisation_id),
                kind: row.kind,
                payload_json: row.payload,
                attempt: row.attempts,
                max_attempts: row.max_attempts,
                owner: lease.owner.to_owned(),
            }),
            "failed" => reclaimed.failed.push(JobId(row.id)),
            other => {
                return Err(StoreError::Other(format!(
                    "a reclaimed job became {other:?}"
                )));
            }
        }
    }
    Ok(reclaimed)
}

/// `text` cut to at most [`ERROR_DETAIL_MAX`] bytes, on a character boundary, so
/// recording a failure never fails because its detail was long (P1).
fn bounded(text: &str) -> &str {
    if text.len() <= ERROR_DETAIL_MAX {
        return text;
    }
    let mut end = ERROR_DETAIL_MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{ERROR_DETAIL_MAX, bounded};

    #[test]
    fn job_06_an_error_detail_is_cut_to_the_schemas_limit_on_a_character_boundary() {
        assert_eq!(bounded("short"), "short");
        let exact = "a".repeat(ERROR_DETAIL_MAX);
        assert_eq!(bounded(&exact), exact);

        // 'é' is 2 bytes and '€' 3, so the limit falls inside a character.
        for text in [
            "é".repeat(ERROR_DETAIL_MAX),
            format!("a{}", "€".repeat(ERROR_DETAIL_MAX)),
        ] {
            let cut = bounded(&text);
            assert!(cut.len() <= ERROR_DETAIL_MAX, "{} bytes", cut.len());
            assert!(
                cut.len() > ERROR_DETAIL_MAX - 4,
                "cut no more than one character"
            );
            assert!(text.starts_with(cut));
        }
    }
}
