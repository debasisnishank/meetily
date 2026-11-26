//! One-time sweep moving plaintext API keys out of SQLite and into the OS
//! credential store.
//!
//! Runs on every startup rather than behind a "already migrated" flag: once the
//! columns are NULL the sweep is two cheap SELECTs, and running it every time
//! makes it self-healing for rows written by an older build (or by a session
//! where the keychain was temporarily unavailable).
//!
//! Migration is best-effort per key. If the credential store rejects a write,
//! that key stays in its plaintext column and remains readable — a partially
//! migrated database is fine, since the read path checks the keychain first
//! and falls back to the column.

use log::{info, warn};
use sqlx::{Row, SqlitePool};

use super::{delete_secret, set_secret, summary_account, transcript_account, CUSTOM_OPENAI_ACCOUNT};
use crate::summary::CustomOpenAIConfig;

/// `settings` table: (column name, summary provider name).
const SUMMARY_KEY_COLUMNS: &[(&str, &str)] = &[
    ("openaiApiKey", "openai"),
    ("anthropicApiKey", "claude"),
    ("ollamaApiKey", "ollama"),
    ("groqApiKey", "groq"),
    ("openRouterApiKey", "openrouter"),
    ("geminiApiKey", "gemini"),
];

/// `transcript_settings` table: (column name, transcript provider name).
const TRANSCRIPT_KEY_COLUMNS: &[(&str, &str)] = &[
    ("whisperApiKey", "localWhisper"),
    ("deepgramApiKey", "deepgram"),
    ("elevenLabsApiKey", "elevenLabs"),
    ("groqApiKey", "groq"),
    ("openaiApiKey", "openai"),
];

/// Moves every plaintext API key found in the database into the OS credential
/// store, clearing the column on success.
///
/// Never returns `Err` for a single key that could not be moved — callers use
/// this at startup and must not fail app launch over it.
pub async fn migrate_plaintext_api_keys(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let mut migrated = 0usize;

    migrated += migrate_table(pool, "settings", SUMMARY_KEY_COLUMNS, summary_account).await?;
    migrated += migrate_table(
        pool,
        "transcript_settings",
        TRANSCRIPT_KEY_COLUMNS,
        transcript_account,
    )
    .await?;
    migrated += migrate_custom_openai_key(pool).await?;

    if migrated > 0 {
        info!(
            "🔐 Moved {} plaintext API key(s) from the database into the OS credential store",
            migrated
        );
    }

    Ok(())
}

/// Migrates the key columns of a single settings table. Returns how many keys moved.
async fn migrate_table(
    pool: &SqlitePool,
    table: &str,
    columns: &[(&str, &str)],
    account_for: fn(&str) -> String,
) -> Result<usize, sqlx::Error> {
    let select_list = columns
        .iter()
        .map(|(column, _)| format!("\"{}\"", column))
        .collect::<Vec<_>>()
        .join(", ");

    let query = format!("SELECT {} FROM {} WHERE id = '1' LIMIT 1", select_list, table);

    // A missing table or column means an older schema than this build expects;
    // there is nothing to migrate and startup should continue regardless.
    let row = match sqlx::query(&query).fetch_optional(pool).await {
        Ok(Some(row)) => row,
        Ok(None) => return Ok(0),
        Err(e) => {
            warn!("Skipping key migration for '{}': {}", table, e);
            return Ok(0);
        }
    };

    let mut migrated = 0usize;

    for (column, provider) in columns {
        let value: Option<String> = row.try_get(*column).unwrap_or(None);
        let Some(key) = value.filter(|k| !k.trim().is_empty()) else {
            continue;
        };

        let account = account_for(provider);
        if let Err(e) = set_secret(&account, &key).await {
            warn!(
                "Could not move '{}' key into the OS credential store ({}); leaving it in {}.{}",
                provider, e, table, column
            );
            continue;
        }

        let clear = format!("UPDATE {} SET \"{}\" = NULL WHERE id = '1'", table, column);
        if let Err(e) = sqlx::query(&clear).execute(pool).await {
            // The key is now in both places. Drop the keychain copy so the two
            // never diverge — the plaintext column is still the working value.
            warn!(
                "Stored '{}' key in the credential store but failed to clear {}.{}: {}",
                provider, table, column, e
            );
            let _ = delete_secret(&account).await;
            continue;
        }

        migrated += 1;
    }

    Ok(migrated)
}

/// Strips `apiKey` out of the `customOpenAIConfig` JSON blob and into the keychain.
async fn migrate_custom_openai_key(pool: &SqlitePool) -> Result<usize, sqlx::Error> {
    let row = match sqlx::query("SELECT customOpenAIConfig FROM settings WHERE id = '1' LIMIT 1")
        .fetch_optional(pool)
        .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return Ok(0),
        Err(e) => {
            warn!("Skipping custom OpenAI key migration: {}", e);
            return Ok(0);
        }
    };

    let Some(json) = row
        .try_get::<Option<String>, _>("customOpenAIConfig")
        .unwrap_or(None)
    else {
        return Ok(0);
    };

    let mut config: CustomOpenAIConfig = match serde_json::from_str(&json) {
        Ok(config) => config,
        Err(e) => {
            warn!("Skipping custom OpenAI key migration, config is not valid JSON: {}", e);
            return Ok(0);
        }
    };

    let Some(key) = config.api_key.take().filter(|k| !k.trim().is_empty()) else {
        return Ok(0);
    };

    if let Err(e) = set_secret(CUSTOM_OPENAI_ACCOUNT, &key).await {
        warn!(
            "Could not move the custom OpenAI key into the OS credential store ({}); \
             leaving it in settings.customOpenAIConfig",
            e
        );
        return Ok(0);
    }

    // `config.api_key` was taken above, so this re-serializes without the key.
    let stripped = match serde_json::to_string(&config) {
        Ok(stripped) => stripped,
        Err(e) => {
            warn!("Failed to re-serialize custom OpenAI config without the key: {}", e);
            let _ = delete_secret(CUSTOM_OPENAI_ACCOUNT).await;
            return Ok(0);
        }
    };

    if let Err(e) = sqlx::query("UPDATE settings SET customOpenAIConfig = $1 WHERE id = '1'")
        .bind(&stripped)
        .execute(pool)
        .await
    {
        warn!("Failed to strip the key from settings.customOpenAIConfig: {}", e);
        let _ = delete_secret(CUSTOM_OPENAI_ACCOUNT).await;
        return Ok(0);
    }

    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::repositories::setting::SettingsRepository;

    /// Builds an in-memory database seeded with plaintext keys, as an
    /// installation from before the keychain existed would have.
    async fn seeded_pool() -> SqlitePool {
        // max_connections(1): every connection to `:memory:` gets its own
        // database, so the pool must never hand out a second one.
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        sqlx::query(
            r#"CREATE TABLE settings (
                id TEXT PRIMARY KEY, provider TEXT NOT NULL, model TEXT NOT NULL,
                whisperModel TEXT NOT NULL, groqApiKey TEXT, openaiApiKey TEXT,
                anthropicApiKey TEXT, ollamaApiKey TEXT, openRouterApiKey TEXT,
                geminiApiKey TEXT, ollamaEndpoint TEXT, customOpenAIConfig TEXT
            )"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"CREATE TABLE transcript_settings (
                id TEXT PRIMARY KEY, provider TEXT NOT NULL, model TEXT NOT NULL,
                whisperApiKey TEXT, deepgramApiKey TEXT, elevenLabsApiKey TEXT,
                groqApiKey TEXT, openaiApiKey TEXT
            )"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"INSERT INTO settings
               (id, provider, model, whisperModel, openaiApiKey, anthropicApiKey, groqApiKey, customOpenAIConfig)
               VALUES ('1', 'openai', 'gpt-4o', 'large-v3', 'sk-summary-openai', 'sk-ant-key', 'gsk-summary', $1)"#,
        )
        .bind(r#"{"endpoint":"http://localhost:8000/v1","apiKey":"sk-custom","model":"llama-3-70b","maxTokens":null,"temperature":null,"topP":null}"#)
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            r#"INSERT INTO transcript_settings (id, provider, model, deepgramApiKey, groqApiKey)
               VALUES ('1', 'deepgram', 'nova-2', 'dg-key', 'gsk-transcript')"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        pool
    }

    async fn column(pool: &SqlitePool, table: &str, column: &str) -> Option<String> {
        let query = format!("SELECT \"{}\" FROM {} WHERE id = '1'", column, table);
        sqlx::query_scalar::<_, Option<String>>(&query)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn cleanup() {
        for account in [
            summary_account("openai"),
            summary_account("claude"),
            summary_account("groq"),
            transcript_account("deepgram"),
            transcript_account("groq"),
            CUSTOM_OPENAI_ACCOUNT.to_string(),
        ] {
            let _ = delete_secret(&account).await;
        }
    }

    /// Plaintext keys move to the credential store, the columns are emptied, and
    /// the values still read back through the repository.
    ///
    /// Skips itself if this machine has no usable credential store, since the
    /// documented behaviour there is to leave the plaintext columns alone.
    #[tokio::test]
    async fn migrates_plaintext_keys_into_the_credential_store() {
        cleanup().await;
        let pool = seeded_pool().await;

        migrate_plaintext_api_keys(&pool).await.unwrap();

        if crate::secrets::get_secret(&summary_account("openai")).await.is_none() {
            eprintln!("skipping: no usable OS credential store on this machine");
            cleanup().await;
            return;
        }

        // Nothing readable is left behind in the database.
        assert_eq!(column(&pool, "settings", "openaiApiKey").await, None);
        assert_eq!(column(&pool, "settings", "anthropicApiKey").await, None);
        assert_eq!(column(&pool, "settings", "groqApiKey").await, None);
        assert_eq!(column(&pool, "transcript_settings", "deepgramApiKey").await, None);
        assert_eq!(column(&pool, "transcript_settings", "groqApiKey").await, None);

        let stored_config = column(&pool, "settings", "customOpenAIConfig").await.unwrap();
        assert!(
            !stored_config.contains("sk-custom"),
            "custom OpenAI key still present in the settings JSON: {}",
            stored_config
        );

        // ...and every key still resolves through the repository.
        assert_eq!(
            SettingsRepository::get_api_key(&pool, "openai").await.unwrap(),
            Some("sk-summary-openai".to_string())
        );
        assert_eq!(
            SettingsRepository::get_api_key(&pool, "claude").await.unwrap(),
            Some("sk-ant-key".to_string())
        );
        assert_eq!(
            SettingsRepository::get_transcript_api_key(&pool, "deepgram").await.unwrap(),
            Some("dg-key".to_string())
        );

        // Summary and transcript providers share column names but not values.
        assert_eq!(
            SettingsRepository::get_api_key(&pool, "groq").await.unwrap(),
            Some("gsk-summary".to_string())
        );
        assert_eq!(
            SettingsRepository::get_transcript_api_key(&pool, "groq").await.unwrap(),
            Some("gsk-transcript".to_string())
        );

        let config = SettingsRepository::get_custom_openai_config(&pool)
            .await
            .unwrap()
            .expect("custom OpenAI config should survive migration");
        assert_eq!(config.api_key.as_deref(), Some("sk-custom"));
        assert_eq!(config.model, "llama-3-70b");

        cleanup().await;
    }

    /// Providers with no key stored must read back as `None` rather than
    /// erroring on a NULL column.
    #[tokio::test]
    async fn missing_keys_read_back_as_none() {
        let pool = seeded_pool().await;

        assert_eq!(
            SettingsRepository::get_api_key(&pool, "openrouter").await.unwrap(),
            None
        );
        assert_eq!(
            SettingsRepository::get_api_key(&pool, "builtin-ai").await.unwrap(),
            None
        );
        assert_eq!(
            SettingsRepository::get_transcript_api_key(&pool, "elevenLabs").await.unwrap(),
            None
        );
    }
}
