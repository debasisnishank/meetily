// Minimal Google Calendar API v3 client — finds events carrying a Google Meet, Zoom, or Teams
// link, either via structured `conferenceData` or a plain link pasted into the location/
// description text (the common case for Zoom/Teams, which most organizers don't integrate via
// a formal Calendar add-on).

use super::{Attendee, CalendarEvent};
use crate::meeting_platform::MeetingPlatform;
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

const EVENTS_ENDPOINT: &str = "https://www.googleapis.com/calendar/v3/calendars/primary/events";

static ZOOM_LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://[\w.-]*zoom\.us/j/\d+(?:\?\S*)?").unwrap());
static TEAMS_LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https?://teams\.microsoft\.com/l/meetup-join/\S+").unwrap()
});
static MEET_LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"https?://meet\.google\.com/[a-z-]+").unwrap());

#[derive(Debug, Deserialize)]
struct EventsListResponse {
    #[serde(default)]
    items: Vec<RawEvent>,
}

#[derive(Debug, Deserialize)]
struct RawEvent {
    id: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    description: Option<String>,
    start: RawEventTime,
    end: RawEventTime,
    #[serde(default)]
    attendees: Vec<RawAttendee>,
    #[serde(default, rename = "conferenceData")]
    conference_data: Option<RawConferenceData>,
}

#[derive(Debug, Deserialize)]
struct RawEventTime {
    #[serde(rename = "dateTime")]
    date_time: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct RawAttendee {
    email: String,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawConferenceData {
    #[serde(default, rename = "entryPoints")]
    entry_points: Vec<RawEntryPoint>,
    #[serde(default, rename = "conferenceSolution")]
    conference_solution: Option<RawConferenceSolution>,
}

#[derive(Debug, Deserialize)]
struct RawEntryPoint {
    #[serde(rename = "entryPointType")]
    entry_point_type: String,
    uri: String,
}

/// Populated when a third-party add-on (Zoom, Teams) attaches conference data to the invite —
/// `name` holds a human-readable label like "Zoom Meeting" or "Microsoft Teams".
#[derive(Debug, Deserialize)]
struct RawConferenceSolution {
    #[serde(default)]
    name: Option<String>,
}

/// Best-effort platform guess from a solution name or URL — checked against known substrings/
/// domains, defaulting to `GoogleMeet` only when nothing else matches (the historical behavior,
/// preserved since Meet was this integration's original and still primary target).
fn detect_platform(solution_name: Option<&str>, url: &str) -> MeetingPlatform {
    let lower_name = solution_name.unwrap_or_default().to_lowercase();
    let lower_url = url.to_lowercase();
    if lower_name.contains("zoom") || lower_url.contains("zoom.us") {
        MeetingPlatform::Zoom
    } else if lower_name.contains("teams") || lower_url.contains("teams.microsoft.com") {
        MeetingPlatform::Teams
    } else {
        MeetingPlatform::GoogleMeet
    }
}

/// Finds a conferencing link and its platform for one event: structured `conferenceData` first
/// (authoritative when present), then a regex search over `location`, then `description` — the
/// common case for Zoom/Teams invites that are just a pasted link with no formal integration.
fn find_conference_link(raw: &RawEvent) -> Option<(String, MeetingPlatform)> {
    if let Some(cd) = &raw.conference_data {
        if let Some(entry) = cd.entry_points.iter().find(|ep| ep.entry_point_type == "video") {
            let solution_name = cd.conference_solution.as_ref().and_then(|s| s.name.as_deref());
            return Some((entry.uri.clone(), detect_platform(solution_name, &entry.uri)));
        }
    }

    for text in [raw.location.as_deref(), raw.description.as_deref()] {
        let Some(text) = text else { continue };
        if let Some(m) = MEET_LINK_RE.find(text) {
            return Some((m.as_str().to_string(), MeetingPlatform::GoogleMeet));
        }
        if let Some(m) = ZOOM_LINK_RE.find(text) {
            return Some((m.as_str().to_string(), MeetingPlatform::Zoom));
        }
        if let Some(m) = TEAMS_LINK_RE.find(text) {
            return Some((m.as_str().to_string(), MeetingPlatform::Teams));
        }
    }

    None
}

/// Fetch Google Calendar events in `[time_min, time_max]` that carry a conferencing link (Meet,
/// Zoom, or Teams). Events without one (e.g. plain in-person events) are dropped — they're
/// outside this integration's scope.
pub async fn list_meet_events(
    access_token: &str,
    time_min: DateTime<Utc>,
    time_max: DateTime<Utc>,
) -> Result<Vec<CalendarEvent>> {
    let client = reqwest::Client::new();
    let response = client
        .get(EVENTS_ENDPOINT)
        .bearer_auth(access_token)
        .query(&[
            ("timeMin", time_min.to_rfc3339()),
            ("timeMax", time_max.to_rfc3339()),
            ("singleEvents", "true".to_string()),
            ("orderBy", "startTime".to_string()),
            // Recommended by Google's docs for any client working with conference data; does
            // not affect whether conferenceData is returned on reads (verified directly against
            // the live API — see PR #666 discussion), but harmless to keep.
            ("conferenceDataVersion", "1".to_string()),
        ])
        .send()
        .await?;

    if !response.status().is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(anyhow!("Google Calendar API error: {}", text));
    }

    let parsed: EventsListResponse = response.json().await?;

    let events = parsed
        .items
        .into_iter()
        .filter_map(|raw| {
            let start = raw.start.date_time?;
            let end = raw.end.date_time?;
            let (link, platform) = find_conference_link(&raw)?;

            Some(CalendarEvent {
                id: raw.id.clone(),
                title: raw.summary.clone().unwrap_or_else(|| "Untitled event".to_string()),
                start_time: start,
                end_time: end,
                meet_link: Some(link),
                platform,
                attendees: raw
                    .attendees
                    .into_iter()
                    .map(|a| Attendee {
                        name: a.display_name,
                        email: a.email,
                    })
                    .collect(),
            })
        })
        .collect();

    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bare_event() -> RawEvent {
        RawEvent {
            id: "evt1".to_string(),
            summary: Some("Test event".to_string()),
            location: None,
            description: None,
            start: RawEventTime { date_time: None },
            end: RawEventTime { date_time: None },
            attendees: vec![],
            conference_data: None,
        }
    }

    #[test]
    fn finds_meet_link_from_structured_conference_data() {
        let mut event = bare_event();
        event.conference_data = Some(RawConferenceData {
            entry_points: vec![RawEntryPoint {
                entry_point_type: "video".to_string(),
                uri: "https://meet.google.com/abc-defg-hij".to_string(),
            }],
            conference_solution: Some(RawConferenceSolution {
                name: Some("Google Meet".to_string()),
            }),
        });

        let (link, platform) = find_conference_link(&event).expect("should find a link");
        assert_eq!(link, "https://meet.google.com/abc-defg-hij");
        assert_eq!(platform, MeetingPlatform::GoogleMeet);
    }

    #[test]
    fn detects_zoom_from_conference_solution_name() {
        let mut event = bare_event();
        event.conference_data = Some(RawConferenceData {
            entry_points: vec![RawEntryPoint {
                entry_point_type: "video".to_string(),
                uri: "https://us02web.zoom.us/j/1234567890".to_string(),
            }],
            conference_solution: Some(RawConferenceSolution {
                name: Some("Zoom Meeting".to_string()),
            }),
        });

        let (_, platform) = find_conference_link(&event).expect("should find a link");
        assert_eq!(platform, MeetingPlatform::Zoom);
    }

    #[test]
    fn falls_back_to_zoom_link_in_location_text() {
        let mut event = bare_event();
        event.location = Some("Join here: https://zoom.us/j/9876543210 (password: 1234)".to_string());

        let (link, platform) = find_conference_link(&event).expect("should find a link");
        assert_eq!(link, "https://zoom.us/j/9876543210");
        assert_eq!(platform, MeetingPlatform::Zoom);
    }

    #[test]
    fn falls_back_to_teams_link_in_description_text() {
        let mut event = bare_event();
        event.description = Some(
            "___\nMicrosoft Teams meeting\nJoin: https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0\n___"
                .to_string(),
        );

        let (link, platform) = find_conference_link(&event).expect("should find a link");
        assert!(link.starts_with("https://teams.microsoft.com/l/meetup-join/"));
        assert_eq!(platform, MeetingPlatform::Teams);
    }

    #[test]
    fn prefers_structured_conference_data_over_text_fallback() {
        let mut event = bare_event();
        event.location = Some("Backup link: https://zoom.us/j/1111111111".to_string());
        event.conference_data = Some(RawConferenceData {
            entry_points: vec![RawEntryPoint {
                entry_point_type: "video".to_string(),
                uri: "https://meet.google.com/xyz-uvwx-rst".to_string(),
            }],
            conference_solution: None,
        });

        let (link, platform) = find_conference_link(&event).expect("should find a link");
        assert_eq!(link, "https://meet.google.com/xyz-uvwx-rst");
        assert_eq!(platform, MeetingPlatform::GoogleMeet);
    }

    #[test]
    fn returns_none_when_no_conference_link_present() {
        let event = bare_event();
        assert!(find_conference_link(&event).is_none());
    }
}
