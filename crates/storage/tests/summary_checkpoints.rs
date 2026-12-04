#![allow(clippy::unwrap_used)]

#[tokio::test]
async fn participant_prompt_upgrade_discards_only_unfinished_derived_checkpoints() {
    let db = kw_storage::Db::open_in_memory().await.unwrap();
    let named = Some(r#"[{"displayName":"Fixture Person"}]"#);
    for (status, participants) in [
        ("interrupted", named),
        ("interrupted", None),
        ("succeeded", named),
    ] {
        let id = sqlx::query("INSERT INTO notes(enhanced_content) VALUES ('saved summary')")
            .execute(db.pool())
            .await
            .unwrap()
            .last_insert_rowid();
        sqlx::query("INSERT INTO note_summary_jobs(note_id,status,settings_json,source_transcript,source_participants,expected_revision,completed,chunks_json) VALUES (?,?,'{}','source',?,0,1,?)")
            .bind(id).bind(status).bind(participants).bind(r#"{"old":1}"#).execute(db.pool()).await.unwrap();
    }
    sqlx::raw_sql(include_str!(
        "../migrations/0018_summary_participant_checkpoints.sql"
    ))
    .execute(db.pool())
    .await
    .unwrap();
    let retained: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT chunks_json, completed, enhanced_content FROM note_summary_jobs JOIN notes ON notes.id=note_summary_jobs.note_id ORDER BY note_id")
        .fetch_all(db.pool()).await.unwrap();
    assert_eq!(
        retained,
        vec![
            ("{}".into(), 0, "saved summary".into()),
            (r#"{"old":1}"#.into(), 1, "saved summary".into()),
            (r#"{"old":1}"#.into(), 1, "saved summary".into()),
        ]
    );
}
