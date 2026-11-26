pub mod client;
pub mod commands;
pub mod gmail;
pub mod matcher;
pub mod oauth;

use crate::meeting_platform::MeetingPlatform;
use serde::{Deserialize, Serialize};

/// Google OAuth client credentials + token bundle for Calendar API access.
/// Persisted as a single JSON blob in `settings.googleCalendarConfig`, mirroring
/// how `CustomOpenAIConfig` is stored in `summary::CustomOpenAIConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoogleCalendarConfig {
    pub client_id: String,
    pub client_secret: String,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    /// RFC3339 timestamp of access_token expiry
    pub token_expiry: Option<String>,
    pub scope: Option<String>,
}

impl GoogleCalendarConfig {
    pub fn is_connected(&self) -> bool {
        self.access_token.is_some() && self.refresh_token.is_some()
    }
}

/// A Google Calendar event carrying a video-conferencing link (Google Meet, Zoom, or Teams).
/// `meet_link` keeps its original name for backward compatibility with the existing
/// `calendar_meet_link` DB column and frontend field, even though it may now hold a Zoom/Teams
/// URL — renaming it would need a DB migration for a purely cosmetic change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub start_time: chrono::DateTime<chrono::Utc>,
    pub end_time: chrono::DateTime<chrono::Utc>,
    pub meet_link: Option<String>,
    pub attendees: Vec<Attendee>,
    /// Derived from the link/conferenceSolution, not persisted to the DB — informational only.
    pub platform: MeetingPlatform,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attendee {
    pub name: Option<String>,
    pub email: String,
}
