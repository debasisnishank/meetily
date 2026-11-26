//! OS-keychain backed storage for provider API keys.
//!
//! Keys used to live in plaintext columns of the local SQLite settings tables.
//! They now live in the platform credential store (macOS Keychain, Windows
//! Credential Manager, Linux Secret Service) and the columns are cleared.
//!
//! The credential store is not guaranteed to exist — a Linux box with no
//! D-Bus secret service is the common case. Rather than bricking summarization
//! for those users, every call here degrades to `Ok(None)` / `Err` and lets
//! [`crate::database::repositories::setting`] fall back to the old plaintext
//! columns. The fallback is loud in the logs but never fatal.

use keyring::Entry;
use log::{debug, info, warn};
use std::sync::atomic::{AtomicBool, Ordering};

/// Keychain service name. Matches the bundle identifier in `tauri.conf.json`
/// so credentials are attributable to the app in the OS keychain UI.
const SERVICE: &str = "com.meetily.ai";

/// Set once the platform store has proven unusable, so we stop retrying (and
/// stop logging the same failure) on every subsequent read/write.
static KEYCHAIN_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// Keychain account for a summary/LLM provider's API key.
///
/// Namespaced because `groq` and `openai` appear as both summary and
/// transcript providers with independently stored keys.
pub fn summary_account(provider: &str) -> String {
    format!("summary:{}", provider)
}

/// Keychain account for a transcription provider's API key.
pub fn transcript_account(provider: &str) -> String {
    format!("transcript:{}", provider)
}

/// Keychain account for the custom OpenAI-compatible endpoint's API key.
pub const CUSTOM_OPENAI_ACCOUNT: &str = "summary:custom-openai";

fn mark_unavailable(op: &str, err: &keyring::Error) {
    // NoEntry / Ambiguous are per-credential outcomes, not store failures.
    let is_store_failure = matches!(
        err,
        keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_)
    );

    if is_store_failure && !KEYCHAIN_UNAVAILABLE.swap(true, Ordering::Relaxed) {
        warn!(
            "🔓 OS credential store unavailable ({} failed: {}). \
             Falling back to plaintext API key storage in the local database.",
            op, err
        );
    }
}

fn unavailable() -> bool {
    KEYCHAIN_UNAVAILABLE.load(Ordering::Relaxed)
}

/// Reads a secret from the OS credential store.
///
/// Returns `Ok(None)` both when no such credential exists and when the store
/// is unusable — callers treat "not here" and "can't ask" the same way, by
/// falling back to the plaintext column.
pub async fn get_secret(account: &str) -> Option<String> {
    if unavailable() {
        return None;
    }

    let account = account.to_string();
    let result = tokio::task::spawn_blocking(move || {
        let entry = Entry::new(SERVICE, &account)?;
        entry.get_password()
    })
    .await;

    match result {
        Ok(Ok(password)) => Some(password),
        Ok(Err(keyring::Error::NoEntry)) => None,
        Ok(Err(e)) => {
            mark_unavailable("read", &e);
            None
        }
        Err(join_err) => {
            warn!("Keychain read task failed to join: {}", join_err);
            None
        }
    }
}

/// Writes a secret to the OS credential store.
///
/// `Err` means the caller must persist the value some other way (or surface a
/// failure); it does not mean the value was partially written.
pub async fn set_secret(account: &str, value: &str) -> Result<(), String> {
    if unavailable() {
        return Err("OS credential store is unavailable".to_string());
    }

    let account_owned = account.to_string();
    let value = value.to_string();
    let result = tokio::task::spawn_blocking(move || {
        let entry = Entry::new(SERVICE, &account_owned)?;
        entry.set_password(&value)
    })
    .await;

    match result {
        Ok(Ok(())) => {
            debug!("Stored secret for '{}' in OS credential store", account);
            Ok(())
        }
        Ok(Err(e)) => {
            mark_unavailable("write", &e);
            Err(e.to_string())
        }
        Err(join_err) => Err(format!("Keychain write task failed to join: {}", join_err)),
    }
}

/// Removes a secret from the OS credential store.
///
/// A missing credential is success — this is used on delete paths where the
/// key may only ever have existed in the plaintext column.
pub async fn delete_secret(account: &str) -> Result<(), String> {
    if unavailable() {
        return Ok(());
    }

    let account_owned = account.to_string();
    let result = tokio::task::spawn_blocking(move || {
        let entry = Entry::new(SERVICE, &account_owned)?;
        entry.delete_credential()
    })
    .await;

    match result {
        Ok(Ok(())) => {
            info!("Removed secret for '{}' from OS credential store", account);
            Ok(())
        }
        Ok(Err(keyring::Error::NoEntry)) => Ok(()),
        Ok(Err(e)) => {
            mark_unavailable("delete", &e);
            Err(e.to_string())
        }
        Err(join_err) => Err(format!("Keychain delete task failed to join: {}", join_err)),
    }
}

pub mod migration;
