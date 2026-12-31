//! Migration 0032: a profile that dictated through OpenAI because nothing was
//! chosen keeps doing so. No other profile gets a service it didn't choose.
#![allow(clippy::unwrap_used)]

use kw_storage::Db;
use sqlx::{sqlite::SqliteConnectOptions, SqlitePool};

const ROUTE: &str = "transcription.route";

/// What a profile from before 0032 has stored for the route after an upgrade.
/// `dictated` is the service and the text of its one dictation.
async fn upgraded(route: Option<&str>, dictated: Option<(&str, &str)>) -> Option<String> {
    let row = dictated.map(|(provider, text)| (provider, text, Some("dictation")));
    upgraded_with(route, row, None).await
}

/// The same with the kind of the history row, and with one file import: its
/// service and how it ended.
async fn upgraded_with(
    route: Option<&str>,
    history: Option<(&str, &str, Option<&str>)>,
    imported: Option<(&str, &str)>,
) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let mut old = sqlx::migrate!("./migrations");
    old.migrations = old
        .iter()
        .filter(|m| m.version < 32)
        .cloned()
        .collect::<Vec<_>>()
        .into();
    old.run(&pool).await.unwrap();
    if let Some(route) = route {
        sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?)")
            .bind(ROUTE)
            .bind(route)
            .execute(&pool)
            .await
            .unwrap();
    }
    if let Some((provider, text, kind)) = history {
        sqlx::query("INSERT INTO transcriptions (provider, text, route_kind) VALUES (?, ?, ?)")
            .bind(provider)
            .bind(text)
            .bind(kind)
            .execute(&pool)
            .await
            .unwrap();
    }
    if let Some((provider, stage)) = imported {
        sqlx::query("INSERT INTO import_jobs (id, provider, stage) VALUES ('one', ?, ?)")
            .bind(provider)
            .bind(stage)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;

    let db = Db::open(&path).await.unwrap();
    let stored = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(ROUTE)
        .fetch_optional(db.pool())
        .await
        .unwrap();
    db.close().await;
    stored
}

const USED: Option<(&str, &str)> = Some(("openai", "hej"));

#[tokio::test]
async fn a_profile_that_used_the_default_keeps_openai_as_its_choice() {
    assert_eq!(
        upgraded(None, USED).await.as_deref(),
        Some(r#"{"transcriptionMode":"providers","cloudTranscriptionProvider":"openai"}"#)
    );
    // Whatever else the setting holds stays.
    for (before, after) in [
        (
            r#"{"localLanguages":["sv"]}"#,
            r#"{"localLanguages":["sv"],"cloudTranscriptionProvider":"openai"}"#,
        ),
        (
            r#"{"transcriptionMode":"providers","useLocalWhisper":false,"cloudTranscriptionProvider":null}"#,
            r#"{"transcriptionMode":"providers","useLocalWhisper":false,"cloudTranscriptionProvider":"openai"}"#,
        ),
        (
            r#"{"cloudTranscriptionProvider":"  "}"#,
            r#"{"cloudTranscriptionProvider":"openai"}"#,
        ),
    ] {
        assert_eq!(upgraded(Some(before), USED).await.as_deref(), Some(after));
    }
}

#[tokio::test]
async fn a_file_imported_through_openai_counts_as_much_as_a_dictation() {
    let used = Some(("openai", "succeeded"));
    assert_eq!(
        upgraded_with(None, None, used).await.as_deref(),
        Some(r#"{"transcriptionMode":"providers","cloudTranscriptionProvider":"openai"}"#)
    );
    assert_eq!(
        upgraded_with(Some(r#"{"localLanguages":["sv"]}"#), None, used)
            .await
            .as_deref(),
        Some(r#"{"localLanguages":["sv"],"cloudTranscriptionProvider":"openai"}"#)
    );
    // The service is noted before anything is sent, so only success is proof.
    for other in [("openai", "failed"), ("groq", "succeeded")] {
        assert_eq!(upgraded_with(None, None, Some(other)).await, None);
    }
}

#[tokio::test]
async fn a_profile_without_a_dictation_through_openai_is_left_to_choose() {
    for dictated in [
        None,
        Some(("groq", "hej")),
        Some(("local", "hej")),
        // Asked, and nothing came back.
        Some(("openai", "")),
    ] {
        assert_eq!(upgraded(None, dictated).await, None, "{dictated:?}");
        let route = r#"{"localLanguages":["sv"]}"#;
        assert_eq!(
            upgraded(Some(route), dictated).await.as_deref(),
            Some(route),
            "{dictated:?}"
        );
    }
}

/// OpenWhispr writes no kind for a dictation, and names OpenAI for services
/// that aren't. What was imported from it says nothing about a choice here.
#[tokio::test]
async fn history_imported_from_openwhispr_is_no_choice() {
    for kind in [None, Some("translation")] {
        let imported = Some(("openai", "hej", kind));
        assert_eq!(upgraded_with(None, imported, None).await, None, "{kind:?}");
        let route = r#"{"localLanguages":["sv"]}"#;
        assert_eq!(
            upgraded_with(Some(route), imported, None).await.as_deref(),
            Some(route),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_choice_already_made_is_left_alone() {
    for route in [
        r#"{"transcriptionMode":"local"}"#,
        r#"{"useLocalWhisper":true}"#,
        r#"{"transcriptionMode":"self-hosted","remoteTranscriptionUrl":"http://127.0.0.1:9000"}"#,
        r#"{"cloudTranscriptionProvider":"groq"}"#,
        r#"{"cloudTranscriptionProvider":"custom","cloudTranscriptionBaseUrl":"https://speech.example/v1"}"#,
        // Unreadable, and still no reason to refuse to open.
        "broken",
        r#""text""#,
    ] {
        assert_eq!(upgraded(Some(route), USED).await.as_deref(), Some(route));
    }
}
