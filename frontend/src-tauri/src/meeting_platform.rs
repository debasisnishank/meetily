// Shared across `meet_detection` (which platform's call is currently active, from window
// titles) and `calendar` (which platform a scheduled event's conference link is for) — both
// need the same three-way distinction, so it lives here rather than in either module.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MeetingPlatform {
    GoogleMeet,
    Zoom,
    Teams,
}

impl MeetingPlatform {
    pub fn label(&self) -> &'static str {
        match self {
            MeetingPlatform::GoogleMeet => "Google Meet",
            MeetingPlatform::Zoom => "Zoom",
            MeetingPlatform::Teams => "Microsoft Teams",
        }
    }
}
