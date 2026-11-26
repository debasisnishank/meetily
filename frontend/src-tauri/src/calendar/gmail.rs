// Minimal Gmail API client — sends a plain-text email as the connected Google account.
// Reuses the same OAuth token as Calendar access (see oauth.rs's CALENDAR_SCOPE), so there's
// no separate "connect Gmail" step; the account that authorized Calendar access is the sender.

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;

const SEND_ENDPOINT: &str = "https://gmail.googleapis.com/gmail/v1/users/me/messages/send";

/// Builds a minimal RFC 2822 plain-text message and sends it via the Gmail API's `messages.send`
/// endpoint, which always sends as the authenticated user — there's no separate "from" to spoof.
pub async fn send_email(access_token: &str, to: &[String], subject: &str, body: &str) -> Result<()> {
    if to.is_empty() {
        return Err(anyhow!("No recipients provided"));
    }

    let raw_message = build_mime_message(to, subject, body);
    let encoded = URL_SAFE_NO_PAD.encode(raw_message);

    let client = reqwest::Client::new();
    let response = client
        .post(SEND_ENDPOINT)
        .bearer_auth(access_token)
        .json(&serde_json::json!({ "raw": encoded }))
        .send()
        .await?;

    if !response.status().is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(anyhow!("Gmail API error: {}", text));
    }

    Ok(())
}

fn build_mime_message(to: &[String], subject: &str, body: &str) -> String {
    format!(
        "To: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=UTF-8\r\nMIME-Version: 1.0\r\n\r\n{}",
        to.join(", "),
        encode_subject(subject),
        body,
    )
}

/// RFC 2047 encoded-word for non-ASCII subjects (e.g. a meeting title with non-English
/// characters) — a raw UTF-8 `Subject:` header would be technically invalid MIME.
fn encode_subject(subject: &str) -> String {
    if subject.is_ascii() {
        subject.to_string()
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(subject)
        )
    }
}
