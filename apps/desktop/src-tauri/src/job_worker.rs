//! A failed status read is not permission to stop a live job. Only the
//! database declaring this generation obsolete can invalidate the work.
use kw_storage::StorageError;
use std::{future::Future, time::Duration};

/// Share queue pacing and error handling without erasing the job type or
/// conflating a failed claim with a successful claim of an empty queue.
pub(crate) async fn next_job<J, E: Into<StorageError>, F: Future<Output = Result<Option<J>, E>>>(
    queue: &'static str,
    claim: impl Fn() -> F,
) -> J {
    loop {
        match claim().await {
            Ok(Some(job)) => return job,
            Ok(None) => tokio::time::sleep(Duration::from_millis(500)).await,
            Err(error) => {
                tracing::warn!(queue, failure = %error.into().diagnostic(), "could not read job queue");
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Operation {
    Verify,
    Checkpoint,
    Recover,
    RecordFailure,
}

/// For reads and generation-guarded updates only. Never replay a claim,
/// provider request, final commit, or file operation. Bound the time spent
/// retrying while a user-facing operation still holds a model or policy
/// lease. Recovery and failure updates own no such lease and must finish
/// before claiming another job, otherwise a row could stay processing.
pub(crate) async fn retry_storage<T, E: Into<StorageError>, F: Future<Output = Result<T, E>>>(
    operation: Operation,
    attempt: impl Fn() -> F,
) -> Result<T, StorageError> {
    let mut delay = Duration::from_millis(100);
    let mut retries = 0u32;
    loop {
        match attempt().await.map_err(Into::into) {
            Ok(result) => return Ok(result),
            Err(error) => {
                if !error.is_busy()
                    || (retries >= 3
                        && matches!(operation, Operation::Verify | Operation::Checkpoint))
                {
                    tracing::warn!(?operation, failure = %error.diagnostic(), "background job storage operation failed");
                    return Err(error);
                }
                if retries == 0 {
                    tracing::warn!(?operation, failure = %error.diagnostic(), "background job is waiting for storage");
                }
                retries = retries.saturating_add(1);
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(3));
            }
        }
    }
}

pub(crate) async fn while_current<T, E: Into<StorageError>, F: Future<Output = Result<bool, E>>>(
    interval: Duration,
    work: impl Future<Output = T>,
    check: impl Fn() -> F,
) -> Option<T> {
    let invalidated = async {
        loop {
            tokio::time::sleep(interval).await;
            if stop_running(check().await) {
                return;
            }
        }
    };
    tokio::select! {
        result = work => Some(result),
        () = invalidated => None,
    }
}

/// Whether what was read of a running job says to stop it.
fn stop_running<E: Into<StorageError>>(active: Result<bool, E>) -> bool {
    match active {
        Ok(active) => !active,
        Err(error) => {
            tracing::warn!(failure = %error.into().diagnostic(), "could not read a background job's status; leaving it running");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_busy_status_check_waits_for_a_definitive_result_before_sending() {
        for active in [true, false] {
            let reads = std::cell::Cell::new(0);
            let result = retry_storage(Operation::Verify, || {
                let read = reads.get();
                reads.set(read + 1);
                std::future::ready(if read == 0 {
                    Err(sqlx::Error::PoolTimedOut)
                } else {
                    Ok(active)
                })
            })
            .await;
            assert_eq!(result.ok(), Some(active));
            assert_eq!(reads.get(), 2);
        }
    }

    #[tokio::test]
    async fn permanent_or_repeated_read_errors_never_authorize_work() {
        for busy in [false, true] {
            let reads = std::cell::Cell::new(0);
            let result = retry_storage(Operation::Verify, || {
                reads.set(reads.get() + 1);
                std::future::ready(Err::<bool, _>(if busy {
                    sqlx::Error::PoolTimedOut
                } else {
                    sqlx::Error::PoolClosed
                }))
            })
            .await;
            assert!(result.is_err());
            assert_eq!(reads.get(), if busy { 4 } else { 1 });
        }
    }

    #[tokio::test]
    async fn a_failed_summary_is_settled_after_contention_without_replaying_generation(
    ) -> Result<(), sqlx::Error> {
        use kw_notes_core::summary;
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await?;
        sqlx::query("CREATE TABLE note_summary_jobs(note_id INTEGER, generation INTEGER, status TEXT, error TEXT)")
            .execute(&pool).await?;
        sqlx::query("INSERT INTO note_summary_jobs VALUES(1,2,'processing',NULL)")
            .execute(&pool)
            .await?;
        let job = summary::Job {
            note_id: 1,
            generation: 2,
            settings_json: String::new(),
            source_transcript: String::new(),
            source_participants: None,
            source_speakers: None,
            expected_revision: 0,
            chunks_json: String::new(),
        };
        let writes = std::cell::Cell::new(0);
        let settled = retry_storage(Operation::RecordFailure, || async {
            writes.set(writes.get() + 1);
            if writes.get() < 3 {
                return Err(sqlx::Error::PoolTimedOut);
            }
            summary::fail(&pool, &job, "fixture").await
        })
        .await;
        assert!(settled.is_ok());
        assert_eq!(writes.get(), 3);
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM note_summary_jobs")
                .fetch_one(&pool)
                .await?,
            "failed"
        );
        // Even a lost acknowledgment of the failure cannot overwrite a retry.
        sqlx::query("UPDATE note_summary_jobs SET generation=3, status='processing', error=NULL")
            .execute(&pool)
            .await?;
        summary::fail(&pool, &job, "obsolete").await?;
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT status FROM note_summary_jobs")
                .fetch_one(&pool)
                .await?,
            "processing"
        );
        Ok(())
    }

    #[test]
    fn a_job_is_stopped_only_when_it_is_known_not_to_be_the_one_running() {
        assert!(stop_running(Ok::<_, sqlx::Error>(false)));
        assert!(!stop_running(Ok::<_, sqlx::Error>(true)));
        // A read that failed says nothing about the job.
        assert!(!stop_running(Err(sqlx::Error::PoolClosed)));
    }

    #[tokio::test]
    async fn a_transient_error_keeps_work_alive_until_invalidation() {
        let calls = std::cell::Cell::new(0);
        let result = while_current(
            Duration::from_millis(1),
            std::future::pending::<()>(),
            || {
                let count = calls.get();
                calls.set(count + 1);
                std::future::ready(match count {
                    0 => Err(sqlx::Error::PoolClosed),
                    1 => Ok(true),
                    _ => Ok(false),
                })
            },
        )
        .await;
        assert!(result.is_none());
        assert_eq!(calls.get(), 3);
    }
}
