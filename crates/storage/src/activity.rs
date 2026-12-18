//! Download receipts are per catalog asset. A fresh explicit attempt replaces
//! a failed attempt. No URLs, file grants, errors from providers, or content.
use crate::StorageError;
use sqlx::SqlitePool;

pub async fn begin_download(
    pool: &SqlitePool,
    kind: &str,
    asset: &str,
    operation: &str,
) -> Result<bool, StorageError> {
    let claim = sqlx::query(
        "INSERT INTO activity_downloads(kind,asset_id,operation_id,stage)
        VALUES(?,?,?,'running') ON CONFLICT(kind,asset_id) DO UPDATE SET
        stage='running',operation_id=excluded.operation_id,updated_at=CURRENT_TIMESTAMP
        WHERE stage <> 'running'",
    )
    .bind(kind)
    .bind(asset)
    .bind(operation)
    .execute(pool)
    .await?;
    Ok(claim.rows_affected() == 1)
}

pub async fn finish_download(
    pool: &SqlitePool,
    operation: &str,
    succeeded: bool,
) -> Result<(), StorageError> {
    sqlx::query("UPDATE activity_downloads SET stage=?,updated_at=CURRENT_TIMESTAMP WHERE operation_id=? AND stage='running'")
        .bind(if succeeded { "succeeded" } else { "failed" }).bind(operation).execute(pool).await?;
    Ok(())
}

pub async fn interrupt_downloads(pool: &SqlitePool) -> Result<(), StorageError> {
    sqlx::query("UPDATE activity_downloads SET stage='interrupted',updated_at=CURRENT_TIMESTAMP WHERE stage='running'")
        .execute(pool).await?;
    Ok(())
}
