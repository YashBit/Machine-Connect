//! L1: the job queue and the submissions log (BUILD_README §3.1, §3.2, §4; D36) against a
//! real Postgres 18. Each test gets a fresh database (`#[sqlx::test]`). Start the server
//! first: `docker compose -f dev/compose.yml up -d --wait` (`dev/README.md`).

#![allow(clippy::unwrap_used, missing_docs)]

use std::collections::BTreeSet;
use std::time::Duration;

use lg_store::StoreError;
use lg_store::ids::{JobId, OrganisationId, SubmissionId};
use lg_store::jobs::{self, AfterFailure, Enqueued, Failure, NewJob, TakenJob};
use lg_store::lease::Lease;
use lg_store::submissions::{self, Advanced, InFlight, Start, Status, Step};
use lg_testkit::db::{self, World};
use sqlx::{PgConnection, PgPool};

const KIND: &str = "allocate_party";
const MINUTE_MS: u64 = 60_000;

fn lease(owner: &str, ttl_ms: u64) -> Lease<'_> {
    Lease {
        owner,
        ttl: Duration::from_millis(ttl_ms),
    }
}

fn new_job(world: &World, kind: &'static str, hash: u8, max_attempts: i32) -> NewJob<'static> {
    NewJob {
        organisation: world.organisation,
        kind,
        request_hash: [hash; 32],
        payload_json: r#"{"party_hint": "research-firm"}"#,
        max_attempts,
    }
}

async fn enqueued(conn: &mut PgConnection, job: &NewJob<'_>) -> JobId {
    match jobs::enqueue(conn, job).await.unwrap() {
        Enqueued::New(id) => id,
        Enqueued::Repeat(id) => panic!("{id:?} was already there"),
    }
}

/// Takes exactly one due job of [`KIND`].
async fn take_one(conn: &mut PgConnection, owner: &str) -> TakenJob {
    let mut taken = jobs::take_due(conn, KIND, lease(owner, MINUTE_MS), 1)
        .await
        .unwrap();
    assert_eq!(taken.len(), 1, "one job due");
    taken.remove(0)
}

async fn nothing_due(conn: &mut PgConnection) -> bool {
    jobs::take_due(conn, KIND, lease("anyone", MINUTE_MS), 10)
        .await
        .unwrap()
        .is_empty()
}

async fn job_row(pool: &PgPool, id: JobId) -> (String, Option<String>, Option<String>, bool) {
    sqlx::query_as(
        "SELECT status, lease_owner, last_error_reason, completed_at IS NOT NULL
         FROM jobs WHERE id = $1",
    )
    .bind(id.0)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn job_02_asking_again_finds_the_first_job_and_never_another_organisations(pool: PgPool) {
    let ours = db::world(&pool).await;
    let theirs = db::world(&pool).await;
    let mut conn = pool.acquire().await.unwrap();

    let job = new_job(&ours, KIND, 1, 20);
    let first = enqueued(&mut conn, &job).await;
    assert_eq!(
        jobs::enqueue(&mut conn, &job).await.unwrap(),
        Enqueued::Repeat(first)
    );
    // The hash is the request: the same hash with another payload is the same job.
    let reworded = NewJob {
        payload_json: r#"{"party_hint": "other"}"#,
        ..job
    };
    assert_eq!(
        jobs::enqueue(&mut conn, &reworded).await.unwrap(),
        Enqueued::Repeat(first)
    );

    // The same hash from another organisation means the hash left the organisation out:
    // a bug, and never the other organisation's job.
    let elsewhere = NewJob {
        organisation: theirs.organisation,
        ..job
    };
    let refused = jobs::enqueue(&mut conn, &elsewhere).await;
    assert!(matches!(refused, Err(StoreError::Other(_))), "{refused:?}");

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn job_03_workers_racing_take_only_due_jobs_of_their_kind_each_once(pool: PgPool) {
    let world = db::world(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let mut due = BTreeSet::new();
    for hash in 1..=3 {
        due.insert(enqueued(&mut conn, &new_job(&world, KIND, hash, 20)).await);
    }
    let later = enqueued(&mut conn, &new_job(&world, KIND, 4, 20)).await;
    sqlx::query("UPDATE jobs SET next_attempt_at = now() + interval '1 hour' WHERE id = $1")
        .bind(later.0)
        .execute(&pool)
        .await
        .unwrap();
    enqueued(&mut conn, &new_job(&world, "other_kind", 5, 20)).await;

    let mut a = pool.acquire().await.unwrap();
    let mut b = pool.acquire().await.unwrap();
    let (took_a, took_b) = tokio::join!(
        jobs::take_due(&mut a, KIND, lease("worker-a", MINUTE_MS), 10),
        jobs::take_due(&mut b, KIND, lease("worker-b", MINUTE_MS), 10),
    );
    let (took_a, took_b) = (took_a.unwrap(), took_b.unwrap());
    let ids_a: BTreeSet<JobId> = took_a.iter().map(|job| job.id).collect();
    let ids_b: BTreeSet<JobId> = took_b.iter().map(|job| job.id).collect();
    assert!(ids_a.is_disjoint(&ids_b), "a job went to two workers");
    assert_eq!(&ids_a | &ids_b, due, "every due job, and only those");

    for (taken, owner) in [(&took_a, "worker-a"), (&took_b, "worker-b")] {
        for job in taken {
            assert_eq!(
                (job.attempt, job.owner.as_str(), job.kind.as_str()),
                (1, owner, KIND)
            );
            let (status, holder, _, _) = job_row(&pool, job.id).await;
            assert_eq!(
                (status.as_str(), holder.as_deref()),
                ("processing", Some(owner))
            );
        }
    }
    // The later job isn't due yet, and the other kind is another worker's.
    assert!(nothing_due(&mut conn).await);
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn job_04_a_failed_attempt_retries_until_the_attempts_run_out_and_only_its_holder_moves_it(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let failure = Failure {
        reason: "ledger_unavailable",
        detail: "503 from the participant",
    };

    let id = enqueued(&mut conn, &new_job(&world, KIND, 1, 2)).await;
    let first = take_one(&mut conn, "worker-a").await;
    assert_eq!((first.id, first.attempt), (id, 1));
    let intruder = TakenJob {
        owner: "worker-b".to_owned(),
        ..first.clone()
    };
    assert!(
        !jobs::complete(&mut conn, &intruder).await.unwrap(),
        "only the holder"
    );
    assert_eq!(
        jobs::retry_later(&mut conn, &first, Duration::ZERO, &failure)
            .await
            .unwrap(),
        AfterFailure::Retrying
    );
    assert!(
        !jobs::complete(&mut conn, &first).await.unwrap(),
        "that attempt is over"
    );

    let second = take_one(&mut conn, "worker-a").await;
    assert_eq!((second.id, second.attempt), (id, 2));
    assert_eq!(
        jobs::retry_later(&mut conn, &second, Duration::ZERO, &failure)
            .await
            .unwrap(),
        AfterFailure::Failed,
        "the attempts ran out"
    );
    assert_eq!(
        jobs::retry_later(&mut conn, &second, Duration::ZERO, &failure)
            .await
            .unwrap(),
        AfterFailure::LeaseLost
    );
    assert_eq!(
        job_row(&pool, id).await,
        (
            "failed".to_owned(),
            None,
            Some("ledger_unavailable".to_owned()),
            true
        )
    );
    assert!(
        nothing_due(&mut conn).await,
        "a failed job never runs again"
    );

    // A retry waits for its delay.
    let waiting = enqueued(&mut conn, &new_job(&world, KIND, 2, 5)).await;
    let taken = take_one(&mut conn, "worker-a").await;
    assert_eq!(taken.id, waiting);
    assert_eq!(
        jobs::retry_later(&mut conn, &taken, Duration::from_secs(3600), &failure)
            .await
            .unwrap(),
        AfterFailure::Retrying
    );
    assert!(nothing_due(&mut conn).await, "not due for an hour");

    // Completed once.
    let done = enqueued(&mut conn, &new_job(&world, KIND, 3, 5)).await;
    let taken = take_one(&mut conn, "worker-a").await;
    assert_eq!(taken.id, done);
    assert!(jobs::complete(&mut conn, &taken).await.unwrap());
    assert!(!jobs::complete(&mut conn, &taken).await.unwrap());
    assert_eq!(job_row(&pool, done).await.0, "completed");

    // Failed at once when no retry can help, with a detail longer than the schema keeps.
    let hopeless = enqueued(&mut conn, &new_job(&world, KIND, 4, 5)).await;
    let taken = take_one(&mut conn, "worker-a").await;
    assert_eq!(taken.id, hopeless);
    let long = "é".repeat(jobs::ERROR_DETAIL_MAX);
    let rejected = Failure {
        reason: "definitely_rejected",
        detail: &long,
    };
    assert!(jobs::fail(&mut conn, &taken, &rejected).await.unwrap());
    let kept: i32 =
        sqlx::query_scalar("SELECT octet_length(last_error_detail) FROM jobs WHERE id = $1")
            .bind(hopeless.0)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(usize::try_from(kept).unwrap(), jobs::ERROR_DETAIL_MAX);
    assert_eq!(job_row(&pool, hopeless).await.0, "failed");
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn job_05_a_job_whose_lease_ran_out_goes_to_a_new_owner_or_fails_and_the_old_holder_is_fenced_off(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let mut conn = pool.acquire().await.unwrap();
    let retried = enqueued(&mut conn, &new_job(&world, KIND, 1, 3)).await;
    let last_try = enqueued(&mut conn, &new_job(&world, KIND, 2, 1)).await;
    // worker-a takes both with a lease that ends at once, then stalls.
    let stalled = jobs::take_due(&mut conn, KIND, lease("worker-a", 0), 10)
        .await
        .unwrap();
    assert_eq!(stalled.len(), 2);
    // worker-c's job has a live lease.
    let healthy = enqueued(&mut conn, &new_job(&world, KIND, 3, 3)).await;
    assert_eq!(take_one(&mut conn, "worker-c").await.id, healthy);
    tokio::time::sleep(Duration::from_millis(50)).await;

    let reclaimed = jobs::reclaim(&mut conn, KIND, lease("worker-b", MINUTE_MS), 10)
        .await
        .unwrap();
    assert_eq!(reclaimed.failed, vec![last_try]);
    assert_eq!(reclaimed.taken.len(), 1);
    let taken = &reclaimed.taken[0];
    assert_eq!(
        (taken.id, taken.attempt, taken.owner.as_str()),
        (retried, 2, "worker-b")
    );

    // worker-a wakes up: its attempt is over.
    let old = stalled.iter().find(|job| job.id == retried).unwrap();
    assert!(
        !jobs::complete(&mut conn, old).await.unwrap(),
        "the old holder is fenced off"
    );
    assert!(jobs::complete(&mut conn, taken).await.unwrap());

    let (status, holder, reason, finished) = job_row(&pool, last_try).await;
    assert_eq!(
        (status.as_str(), holder, reason.as_deref(), finished),
        ("failed", None, Some(jobs::LEASE_EXPIRED), true)
    );

    // Nothing left to reclaim, and a live lease is never taken.
    let again = jobs::reclaim(&mut conn, KIND, lease("worker-b", MINUTE_MS), 10)
        .await
        .unwrap();
    assert!(again.taken.is_empty() && again.failed.is_empty());
    assert_eq!(job_row(&pool, healthy).await.1.as_deref(), Some("worker-c"));
}

async fn advance(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
    step: Step<'_>,
) -> Advanced {
    submissions::advance(conn, organisation, id, step, None)
        .await
        .unwrap()
}

async fn moves(
    conn: &mut PgConnection,
    organisation: OrganisationId,
    id: SubmissionId,
) -> Vec<(Option<Status>, Status)> {
    submissions::history(conn, organisation, id)
        .await
        .unwrap()
        .into_iter()
        .map(|step| (step.from, step.to))
        .collect()
}

async fn submission_row(
    pool: &PgPool,
    id: SubmissionId,
) -> (String, Option<i64>, Option<String>, Option<String>) {
    sqlx::query_as(
        "SELECT status, offset_lower_bound, lease_owner, update_id FROM submissions WHERE id = $1",
    )
    .bind(id.0)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn prepare(prepared_hash: &[u8]) -> Step<'_> {
    Step::Prepared { prepared_hash }
}

fn executing(prepared_hash: &[u8]) -> Step<'_> {
    Step::Executing {
        prepared_hash,
        offset_lower_bound: 7,
        lease: lease("api-1", MINUTE_MS),
    }
}

fn drain(owner: &str, ttl_ms: u64) -> Start<'_> {
    Start::Drain {
        offset_lower_bound: 1,
        lease: lease(owner, ttl_ms),
    }
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sub_03_an_organisation_signed_command_is_prepared_once_and_executes_only_as_prepared(
    pool: PgPool,
) {
    use Status::{Failed, Preflight, PrepareAllowed, PrepareRecorded};

    let world = db::world(&pool).await;
    let stranger = db::world(&pool).await;
    let org = world.organisation;
    let mut conn = pool.acquire().await.unwrap();
    let command = submissions::create(
        &mut conn,
        org,
        KIND,
        Start::Prepare,
        Some(r#"{"asked_by": "onboarding"}"#),
    )
    .await
    .unwrap();
    let prepared: &[u8] = &[0xA1; 32];
    let other: &[u8] = &[0xB2; 32];

    // Nothing is sent before it is prepared and signed: the write-ahead can't be skipped.
    assert_eq!(
        advance(&mut conn, org, command, Step::Submitted { update_id: None }).await,
        Advanced::Elsewhere(PrepareAllowed)
    );
    assert_eq!(
        advance(&mut conn, org, command, prepare(prepared)).await,
        Advanced::Moved
    );
    // Prepared once (wallet-backend's prepare guard).
    assert_eq!(
        advance(&mut conn, org, command, prepare(other)).await,
        Advanced::Elsewhere(PrepareRecorded)
    );
    // It executes only with the transaction that was prepared.
    assert_eq!(
        advance(&mut conn, org, command, executing(other)).await,
        Advanced::OtherTransaction
    );
    assert_eq!(
        advance(&mut conn, org, command, executing(prepared)).await,
        Advanced::Moved
    );
    assert_eq!(
        submission_row(&pool, command).await,
        (
            "preflight".to_owned(),
            Some(7),
            Some("api-1".to_owned()),
            None
        )
    );
    // In flight, it can't be prepared again.
    assert_eq!(
        advance(&mut conn, org, command, prepare(prepared)).await,
        Advanced::Elsewhere(Preflight)
    );
    // Another organisation can neither see nor move it.
    assert_eq!(
        advance(&mut conn, stranger.organisation, command, Step::Failed).await,
        Advanced::Missing
    );
    assert!(
        submissions::history(&mut conn, stranger.organisation, command)
            .await
            .unwrap()
            .is_empty()
    );

    // A failed command stays failed: a retry is a new submission.
    assert_eq!(
        advance(&mut conn, org, command, Step::Failed).await,
        Advanced::Moved
    );
    assert_eq!(
        advance(&mut conn, org, command, prepare(prepared)).await,
        Advanced::Elsewhere(Failed)
    );
    assert_eq!(
        submission_row(&pool, command).await.2,
        None,
        "no lease once final"
    );

    let history = submissions::history(&mut conn, org, command).await.unwrap();
    assert_eq!(
        history
            .iter()
            .map(|step| (step.from, step.to))
            .collect::<Vec<_>>(),
        vec![
            (None, PrepareAllowed),
            (Some(PrepareAllowed), PrepareRecorded),
            (Some(PrepareRecorded), Preflight),
            (Some(Preflight), Failed),
        ]
    );
    let first: serde_json::Value =
        serde_json::from_str(history[0].detail_json.as_deref().unwrap()).unwrap();
    assert_eq!(first, serde_json::json!({"asked_by": "onboarding"}));
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sub_04_a_drain_batch_writes_ahead_and_a_confirmation_that_beats_the_submit_response_wins(
    pool: PgPool,
) {
    use Status::{Confirmed, Preflight, Submitted};

    let world = db::world(&pool).await;
    let org = world.organisation;
    let mut conn = pool.acquire().await.unwrap();
    let batch = submissions::create(
        &mut conn,
        org,
        "drain",
        Start::Drain {
            offset_lower_bound: 42,
            lease: lease("drain-1", MINUTE_MS),
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        submission_row(&pool, batch).await,
        (
            "preflight".to_owned(),
            Some(42),
            Some("drain-1".to_owned()),
            None
        )
    );

    // The completion stream reports the commit before the submit call returns.
    let confirmed = Step::Confirmed {
        update_id: "update-1",
        completion_offset: Some(50),
    };
    assert_eq!(
        advance(&mut conn, org, batch, confirmed).await,
        Advanced::Moved
    );
    assert_eq!(
        advance(
            &mut conn,
            org,
            batch,
            Step::Submitted {
                update_id: Some("update-1")
            }
        )
        .await,
        Advanced::Elsewhere(Confirmed),
        "the late response changes nothing"
    );
    assert_eq!(
        advance(&mut conn, org, batch, confirmed).await,
        Advanced::Elsewhere(Confirmed),
        "confirmed once"
    );
    assert_eq!(
        advance(&mut conn, org, batch, Step::Failed).await,
        Advanced::Elsewhere(Confirmed)
    );
    assert_eq!(
        submission_row(&pool, batch).await,
        (
            "confirmed".to_owned(),
            Some(42),
            None,
            Some("update-1".to_owned())
        )
    );
    assert_eq!(
        moves(&mut conn, org, batch).await,
        vec![(None, Preflight), (Some(Preflight), Confirmed)]
    );

    // The usual order: submitted, then confirmed.
    let next = submissions::create(&mut conn, org, "drain", drain("drain-1", MINUTE_MS), None)
        .await
        .unwrap();
    assert_eq!(
        advance(&mut conn, org, next, Step::Submitted { update_id: None }).await,
        Advanced::Moved
    );
    let done = Step::Confirmed {
        update_id: "update-2",
        completion_offset: Some(60),
    };
    assert_eq!(advance(&mut conn, org, next, done).await, Advanced::Moved);
    assert_eq!(
        moves(&mut conn, org, next).await,
        vec![
            (None, Preflight),
            (Some(Preflight), Submitted),
            (Some(Submitted), Confirmed)
        ]
    );
}

#[sqlx::test(migrator = "lg_store::MIGRATOR")]
async fn sub_05_reconcilers_racing_take_only_in_flight_submissions_past_their_lease_each_once(
    pool: PgPool,
) {
    let world = db::world(&pool).await;
    let org = world.organisation;
    let mut conn = pool.acquire().await.unwrap();
    let stalled = submissions::create(&mut conn, org, "drain", drain("drain-a", 0), None)
        .await
        .unwrap();
    let live = submissions::create(&mut conn, org, "drain", drain("drain-b", 3_600_000), None)
        .await
        .unwrap();
    let sent = submissions::create(&mut conn, org, "drain", drain("drain-c", 0), None)
        .await
        .unwrap();
    assert_eq!(
        advance(
            &mut conn,
            org,
            sent,
            Step::Submitted {
                update_id: Some("update-c")
            }
        )
        .await,
        Advanced::Moved
    );
    let settled = submissions::create(&mut conn, org, "drain", drain("drain-d", 0), None)
        .await
        .unwrap();
    let done = Step::Confirmed {
        update_id: "update-d",
        completion_offset: Some(9),
    };
    assert_eq!(
        advance(&mut conn, org, settled, done).await,
        Advanced::Moved
    );
    submissions::create(&mut conn, org, KIND, Start::Prepare, None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let mut a = pool.acquire().await.unwrap();
    let mut b = pool.acquire().await.unwrap();
    let (took_a, took_b) = tokio::join!(
        submissions::take_in_flight(&mut a, "drain", lease("reconcile-a", MINUTE_MS), 10),
        submissions::take_in_flight(&mut b, "drain", lease("reconcile-b", MINUTE_MS), 10),
    );
    let (took_a, took_b) = (took_a.unwrap(), took_b.unwrap());
    let ids_a: BTreeSet<SubmissionId> = took_a.iter().map(|s| s.id).collect();
    let ids_b: BTreeSet<SubmissionId> = took_b.iter().map(|s| s.id).collect();
    assert!(
        ids_a.is_disjoint(&ids_b),
        "a submission went to two reconcilers"
    );
    assert_eq!(
        &ids_a | &ids_b,
        BTreeSet::from([stalled, sent]),
        "only sent, unsettled submissions whose lease ran out"
    );

    // Each carries what reconcile needs: where to read completions from.
    let all: Vec<InFlight> = took_a.into_iter().chain(took_b).collect();
    let found = |id: SubmissionId| all.iter().find(|s| s.id == id).unwrap();
    assert_eq!(
        (found(stalled).status, found(stalled).offset_lower_bound),
        (Status::Preflight, 1)
    );
    assert_eq!(
        (found(sent).status, found(sent).update_id.as_deref()),
        (Status::Submitted, Some("update-c"))
    );
    assert!(
        submissions::take_in_flight(&mut a, "drain", lease("reconcile-c", MINUTE_MS), 10)
            .await
            .unwrap()
            .is_empty(),
        "every lease is live now"
    );

    // Only a lease's owner renews it.
    assert!(
        submissions::renew_lease(&mut conn, org, live, lease("drain-b", MINUTE_MS))
            .await
            .unwrap()
    );
    assert!(
        !submissions::renew_lease(&mut conn, org, live, lease("drain-x", MINUTE_MS))
            .await
            .unwrap()
    );
    assert!(
        !submissions::renew_lease(&mut conn, org, stalled, lease("drain-a", MINUTE_MS))
            .await
            .unwrap(),
        "drain-a lost it to a reconciler"
    );
    assert_eq!(
        submission_row(&pool, settled).await.2,
        None,
        "no lease once final"
    );
}
