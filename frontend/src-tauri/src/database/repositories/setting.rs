use crate::database::models::{Setting, TranscriptSetting};
use crate::secrets;
use crate::summary::CustomOpenAIConfig;
use log::warn;
use sqlx::SqlitePool;

#[derive(serde::Deserialize, Debug)]
pub struct SaveModelConfigRequest {
    pub provider: String,
    pub model: String,
    #[serde(rename = "whisperModel")]
    pub whisper_model: String,
    #[serde(rename = "apiKey")]
    pub api_key: Option<String>,
    #[serde(rename = "ollamaEndpoint")]
    pub ollama_endpoint: Option<String>,
}

#[derive(serde::Deserialize, Debug)]
pub struct SaveTranscriptConfigRequest {
    pub provider: String,
    pub model: String,
    #[serde(rename = "apiKey")]
    pub api_key: Option<String>,
}

pub struct SettingsRepository;

// Transcript providers: localWhisper, deepgram, elevenLabs, groq, openai
// Summary providers: openai, claude, ollama, groq, added openrouter
// NOTE: Handle data exclusion in the higher layer as this is database abstraction layer(using SELECT *)

impl SettingsRepository {
    pub async fn get_model_config(
        pool: &SqlitePool,
    ) -> std::result::Result<Option<Setting>, sqlx::Error> {
        let setting = sqlx::query_as::<_, Setting>("SELECT * FROM settings LIMIT 1")
            .fetch_optional(pool)
            .await?;
        Ok(setting)
    }

    pub async fn save_model_config(
        pool: &SqlitePool,
        provider: &str,
        model: &str,
        whisper_model: &str,
        ollama_endpoint: Option<&str>,
    ) -> std::result::Result<(), sqlx::Error> {
        // Using id '1' for backward compatibility
        sqlx::query(
            r#"
            INSERT INTO settings (id, provider, model, whisperModel, ollamaEndpoint)
            VALUES ('1', $1, $2, $3, $4)
            ON CONFLICT(id) DO UPDATE SET
                provider = excluded.provider,
                model = excluded.model,
                whisperModel = excluded.whisperModel,
                ollamaEndpoint = excluded.ollamaEndpoint
            "#,
        )
        .bind(provider)
        .bind(model)
        .bind(whisper_model)
        .bind(ollama_endpoint)
        .execute(pool)
        .await?;

        Ok(())
    }

    /// Maps a summary provider to the plaintext column its API key used to live in.
    ///
    /// `Ok(None)` means the provider needs no API key at all. The column is now
    /// only a fallback for keys that could not be moved into the OS keychain.
    fn summary_key_column(provider: &str) -> std::result::Result<Option<&'static str>, sqlx::Error> {
        match provider {
            "openai" => Ok(Some("openaiApiKey")),
            "claude" => Ok(Some("anthropicApiKey")),
            "ollama" => Ok(Some("ollamaApiKey")),
            "groq" => Ok(Some("groqApiKey")),
            "openrouter" => Ok(Some("openRouterApiKey")),
            "builtin-ai" => Ok(None),
            _ => Err(sqlx::Error::Protocol(
                format!("Invalid provider: {}", provider).into(),
            )),
        }
    }

    /// Maps a transcription provider to the plaintext column its API key used to live in.
    fn transcript_key_column(
        provider: &str,
    ) -> std::result::Result<Option<&'static str>, sqlx::Error> {
        match provider {
            "localWhisper" => Ok(Some("whisperApiKey")),
            "deepgram" => Ok(Some("deepgramApiKey")),
            "elevenLabs" => Ok(Some("elevenLabsApiKey")),
            "groq" => Ok(Some("groqApiKey")),
            "openai" => Ok(Some("openaiApiKey")),
            "parakeet" => Ok(None),
            _ => Err(sqlx::Error::Protocol(
                format!("Invalid provider: {}", provider).into(),
            )),
        }
    }

    /// Reads a nullable key column, tolerating both "no row" and "column is NULL".
    async fn read_key_column(
        pool: &SqlitePool,
        table: &str,
        column: &str,
    ) -> std::result::Result<Option<String>, sqlx::Error> {
        let query = format!("SELECT \"{}\" FROM {} WHERE id = '1' LIMIT 1", column, table);
        let value: Option<Option<String>> = sqlx::query_scalar(&query).fetch_optional(pool).await?;
        Ok(value.flatten().filter(|k| !k.trim().is_empty()))
    }

    async fn clear_key_column(
        pool: &SqlitePool,
        table: &str,
        column: &str,
    ) -> std::result::Result<(), sqlx::Error> {
        let query = format!("UPDATE {} SET \"{}\" = NULL WHERE id = '1'", table, column);
        sqlx::query(&query).execute(pool).await?;
        Ok(())
    }

    /// Returns a key found in a plaintext column, moving it into the keychain first.
    ///
    /// Covers rows written before the keychain existed, or during a window where
    /// the credential store was unavailable.
    async fn adopt_plaintext_key(
        pool: &SqlitePool,
        table: &str,
        column: &str,
        account: &str,
        key: String,
    ) -> String {
        if secrets::set_secret(account, &key).await.is_ok() {
            if let Err(e) = Self::clear_key_column(pool, table, column).await {
                warn!(
                    "Moved '{}' into the credential store but failed to clear {}.{}: {}",
                    account, table, column, e
                );
                let _ = secrets::delete_secret(account).await;
            }
        }
        key
    }

    pub async fn save_api_key(
        pool: &SqlitePool,
        provider: &str,
        api_key: &str,
    ) -> std::result::Result<(), sqlx::Error> {
        // Custom OpenAI uses JSON config (customOpenAIConfig) instead of a separate API key column
        if provider == "custom-openai" {
            return Err(sqlx::Error::Protocol(
                "custom-openai provider should use save_custom_openai_config() instead of save_api_key()".into(),
            ));
        }

        let Some(api_key_column) = Self::summary_key_column(provider)? else {
            return Ok(()); // No API key needed
        };

        let account = secrets::summary_account(provider);
        if secrets::set_secret(&account, api_key).await.is_ok() {
            // Never leave a second, plaintext copy behind.
            Self::clear_key_column(pool, "settings", api_key_column).await?;
            return Ok(());
        }

        warn!(
            "Storing the '{}' API key in the local database because the OS credential store is unavailable",
            provider
        );

        let query = format!(
            r#"
            INSERT INTO settings (id, provider, model, whisperModel, "{}")
            VALUES ('1', 'openai', 'gpt-4o-2024-11-20', 'large-v3', $1)
            ON CONFLICT(id) DO UPDATE SET
                "{}" = $1
            "#,
            api_key_column, api_key_column
        );
        sqlx::query(&query).bind(api_key).execute(pool).await?;

        Ok(())
    }

    pub async fn get_api_key(
        pool: &SqlitePool,
        provider: &str,
    ) -> std::result::Result<Option<String>, sqlx::Error> {
        // Custom OpenAI uses JSON config - extract API key from there
        if provider == "custom-openai" {
            let config = Self::get_custom_openai_config(pool).await?;
            return Ok(config.and_then(|c| c.api_key));
        }

        let Some(api_key_column) = Self::summary_key_column(provider)? else {
            return Ok(None); // No API key needed
        };

        let account = secrets::summary_account(provider);
        if let Some(key) = secrets::get_secret(&account).await {
            return Ok(Some(key));
        }

        match Self::read_key_column(pool, "settings", api_key_column).await? {
            Some(key) => Ok(Some(
                Self::adopt_plaintext_key(pool, "settings", api_key_column, &account, key).await,
            )),
            None => Ok(None),
        }
    }

    pub async fn get_transcript_config(
        pool: &SqlitePool,
    ) -> std::result::Result<Option<TranscriptSetting>, sqlx::Error> {
        let setting =
            sqlx::query_as::<_, TranscriptSetting>("SELECT * FROM transcript_settings LIMIT 1")
                .fetch_optional(pool)
                .await?;
        Ok(setting)

    }

    pub async fn save_transcript_config(
        pool: &SqlitePool,
        provider: &str,
        model: &str,
    ) -> std::result::Result<(), sqlx::Error> {
        sqlx::query(
            r#"
            INSERT INTO transcript_settings (id, provider, model)
            VALUES ('1', $1, $2)
            ON CONFLICT(id) DO UPDATE SET
                provider = excluded.provider,
                model = excluded.model
            "#,
        )
        .bind(provider)
        .bind(model)
        .execute(pool)
        .await?;

        Ok(())
    }

    pub async fn save_transcript_api_key(
        pool: &SqlitePool,
        provider: &str,
        api_key: &str,
    ) -> std::result::Result<(), sqlx::Error> {
        let Some(api_key_column) = Self::transcript_key_column(provider)? else {
            return Ok(()); // Parakeet doesn't need an API key
        };

        let account = secrets::transcript_account(provider);
        if secrets::set_secret(&account, api_key).await.is_ok() {
            Self::clear_key_column(pool, "transcript_settings", api_key_column).await?;
            return Ok(());
        }

        warn!(
            "Storing the '{}' transcription API key in the local database because the OS credential store is unavailable",
            provider
        );

        let query = format!(
            r#"
            INSERT INTO transcript_settings (id, provider, model, "{}")
            VALUES ('1', 'parakeet', '{}', $1)
            ON CONFLICT(id) DO UPDATE SET
                "{}" = $1
            "#,
            api_key_column, crate::config::DEFAULT_PARAKEET_MODEL, api_key_column
        );
        sqlx::query(&query).bind(api_key).execute(pool).await?;

        Ok(())
    }

    pub async fn get_transcript_api_key(
        pool: &SqlitePool,
        provider: &str,
    ) -> std::result::Result<Option<String>, sqlx::Error> {
        let Some(api_key_column) = Self::transcript_key_column(provider)? else {
            return Ok(None); // Parakeet doesn't need an API key
        };

        let account = secrets::transcript_account(provider);
        if let Some(key) = secrets::get_secret(&account).await {
            return Ok(Some(key));
        }

        match Self::read_key_column(pool, "transcript_settings", api_key_column).await? {
            Some(key) => Ok(Some(
                Self::adopt_plaintext_key(
                    pool,
                    "transcript_settings",
                    api_key_column,
                    &account,
                    key,
                )
                .await,
            )),
            None => Ok(None),
        }
    }

    pub async fn delete_api_key(
        pool: &SqlitePool,
        provider: &str,
    ) -> std::result::Result<(), sqlx::Error> {
        // Custom OpenAI uses JSON config - clear the entire config
        if provider == "custom-openai" {
            let _ = secrets::delete_secret(secrets::CUSTOM_OPENAI_ACCOUNT).await;
            sqlx::query("UPDATE settings SET customOpenAIConfig = NULL WHERE id = '1'")
                .execute(pool)
                .await?;
            return Ok(());
        }

        let Some(api_key_column) = Self::summary_key_column(provider)? else {
            return Ok(()); // No API key needed
        };

        // Clear both stores: the key may still sit in the column if it was
        // written while the credential store was unavailable.
        let _ = secrets::delete_secret(&secrets::summary_account(provider)).await;
        Self::clear_key_column(pool, "settings", api_key_column).await?;

        Ok(())
    }

    // ===== CUSTOM OPENAI CONFIG METHODS =====

    /// Gets the custom OpenAI configuration from JSON
    ///
    /// # Returns
    /// * `Ok(Some(CustomOpenAIConfig))` - Config exists and is valid JSON
    /// * `Ok(None)` - No config stored
    /// * `Err(sqlx::Error)` - Database error
    pub async fn get_custom_openai_config(
        pool: &SqlitePool,
    ) -> std::result::Result<Option<CustomOpenAIConfig>, sqlx::Error> {
        use sqlx::Row;

        let row = sqlx::query(
            r#"
            SELECT customOpenAIConfig
            FROM settings
            WHERE id = '1'
            LIMIT 1
            "#
        )
        .fetch_optional(pool)
        .await?;

        match row {
            Some(record) => {
                let config_json: Option<String> = record.get("customOpenAIConfig");

                if let Some(json) = config_json {
                    // Parse JSON into CustomOpenAIConfig
                    let mut config: CustomOpenAIConfig = serde_json::from_str(&json)
                        .map_err(|e| sqlx::Error::Protocol(
                            format!("Invalid JSON in customOpenAIConfig: {}", e).into()
                        ))?;

                    // The API key lives in the OS credential store; the JSON blob
                    // only still carries it if the store was unavailable on save.
                    if config.api_key.is_none() {
                        config.api_key = secrets::get_secret(secrets::CUSTOM_OPENAI_ACCOUNT).await;
                    }

                    Ok(Some(config))
                } else {
                    Ok(None)
                }
            }
            None => Ok(None),
        }
    }

    /// Saves the custom OpenAI configuration as JSON
    ///
    /// # Arguments
    /// * `pool` - Database connection pool
    /// * `config` - CustomOpenAIConfig to save (includes endpoint, apiKey, model, maxTokens, temperature, topP)
    ///
    /// # Returns
    /// * `Ok(())` - Config saved successfully
    /// * `Err(sqlx::Error)` - Database or JSON serialization error
    pub async fn save_custom_openai_config(
        pool: &SqlitePool,
        config: &CustomOpenAIConfig,
    ) -> std::result::Result<(), sqlx::Error> {
        // Keep the API key out of the JSON blob: it goes to the OS credential
        // store, and only falls back into the blob if that store is unavailable.
        let mut to_persist = config.clone();
        match config.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
            Some(key) => {
                if secrets::set_secret(secrets::CUSTOM_OPENAI_ACCOUNT, key).await.is_ok() {
                    to_persist.api_key = None;
                } else {
                    warn!(
                        "Storing the custom OpenAI API key in the local database because the OS credential store is unavailable"
                    );
                }
            }
            None => {
                // Endpoint no longer uses a key - drop any previously stored one.
                let _ = secrets::delete_secret(secrets::CUSTOM_OPENAI_ACCOUNT).await;
                to_persist.api_key = None;
            }
        }

        // Serialize config to JSON
        let config_json = serde_json::to_string(&to_persist)
            .map_err(|e| sqlx::Error::Protocol(
                format!("Failed to serialize config to JSON: {}", e).into()
            ))?;

        // Upsert into settings table
        sqlx::query(
            r#"
            INSERT INTO settings (id, provider, model, whisperModel, customOpenAIConfig)
            VALUES ('1', 'custom-openai', $1, 'large-v3', $2)
            ON CONFLICT(id) DO UPDATE SET
                customOpenAIConfig = excluded.customOpenAIConfig
            "#,
        )
        .bind(&config.model)
        .bind(config_json)
        .execute(pool)
        .await?;

        Ok(())
    }

    // ===== GOOGLE CALENDAR CONFIG METHODS =====

    pub async fn get_google_calendar_config(
        pool: &SqlitePool,
    ) -> std::result::Result<Option<crate::calendar::GoogleCalendarConfig>, sqlx::Error> {
        use sqlx::Row;

        let row = sqlx::query("SELECT googleCalendarConfig FROM settings WHERE id = '1' LIMIT 1")
            .fetch_optional(pool)
            .await?;

        match row {
            Some(record) => {
                let config_json: Option<String> = record.get("googleCalendarConfig");
                if let Some(json) = config_json {
                    let config: crate::calendar::GoogleCalendarConfig =
                        serde_json::from_str(&json).map_err(|e| {
                            sqlx::Error::Protocol(
                                format!("Invalid JSON in googleCalendarConfig: {}", e).into(),
                            )
                        })?;
                    Ok(Some(config))
                } else {
                    Ok(None)
                }
            }
            None => Ok(None),
        }
    }

    pub async fn save_google_calendar_config(
        pool: &SqlitePool,
        config: &crate::calendar::GoogleCalendarConfig,
    ) -> std::result::Result<(), sqlx::Error> {
        let config_json = serde_json::to_string(config).map_err(|e| {
            sqlx::Error::Protocol(format!("Failed to serialize calendar config: {}", e).into())
        })?;

        sqlx::query(
            r#"
            INSERT INTO settings (id, provider, model, whisperModel, googleCalendarConfig)
            VALUES ('1', 'openai', 'gpt-4o-2024-11-20', 'large-v3', $1)
            ON CONFLICT(id) DO UPDATE SET
                googleCalendarConfig = excluded.googleCalendarConfig
            "#,
        )
        .bind(config_json)
        .execute(pool)
        .await?;

        Ok(())
    }

    pub async fn clear_google_calendar_config(
        pool: &SqlitePool,
    ) -> std::result::Result<(), sqlx::Error> {
        sqlx::query("UPDATE settings SET googleCalendarConfig = NULL WHERE id = '1'")
            .execute(pool)
            .await?;
        Ok(())
    }

    pub async fn get_auto_detect_meet_enabled(
        pool: &SqlitePool,
    ) -> std::result::Result<bool, sqlx::Error> {
        let value: Option<i64> =
            sqlx::query_scalar("SELECT autoDetectMeetEnabled FROM settings WHERE id = '1' LIMIT 1")
                .fetch_optional(pool)
                .await?;
        Ok(value.unwrap_or(0) != 0)
    }

    pub async fn set_auto_detect_meet_enabled(
        pool: &SqlitePool,
        enabled: bool,
    ) -> std::result::Result<(), sqlx::Error> {
        sqlx::query(
            r#"
            INSERT INTO settings (id, provider, model, whisperModel, autoDetectMeetEnabled)
            VALUES ('1', 'openai', 'gpt-4o-2024-11-20', 'large-v3', $1)
            ON CONFLICT(id) DO UPDATE SET
                autoDetectMeetEnabled = excluded.autoDetectMeetEnabled
            "#,
        )
        .bind(enabled as i64)
        .execute(pool)
        .await?;
        Ok(())
    }
}
