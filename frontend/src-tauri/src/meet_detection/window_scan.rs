// Heuristic detection of an active Google Meet / Zoom / Microsoft Teams call via on-screen
// window titles.
//
// There is no public API to know "a call is active" — this reads window titles via
// CGWindowListCopyWindowInfo (Quartz Window Services) and pattern-matches them against known
// browser tab titles and native meeting-app windows. It can both miss real calls (e.g. a title
// format that doesn't reflect call state) and false-positive (e.g. a Meet tab left open on the
// pre-join lobby). Treat it as a best-effort signal, not a guarantee — this is why it's gated
// behind an opt-in settings toggle.

pub use crate::meeting_platform::MeetingPlatform;

#[cfg(target_os = "macos")]
const BROWSER_OWNER_NAMES: &[&str] = &[
    "Google Chrome",
    "Safari",
    "Firefox",
    "Microsoft Edge",
    "Arc",
    "Brave Browser",
];

#[cfg(target_os = "macos")]
fn looks_like_meet_call(title: &str) -> bool {
    // Observed live: Chrome titles an active Meet call "Meet – <call-code> 🔊" (en-dash, not a
    // hyphen). Match on the "meet" prefix alone rather than the exact separator, since Google
    // can change punctuation without notice and other browsers may render it differently.
    title.to_lowercase().starts_with("meet")
}

#[cfg(target_os = "macos")]
fn looks_like_zoom_web_call(title: &str) -> bool {
    title.to_lowercase().contains("zoom meeting")
}

#[cfg(target_os = "macos")]
fn looks_like_teams_web_call(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.contains("| microsoft teams") || lower.contains("meeting in progress")
}

/// Browser tab title rules, checked in order for any window owned by a known browser.
#[cfg(target_os = "macos")]
const BROWSER_RULES: &[(fn(&str) -> bool, MeetingPlatform)] = &[
    (looks_like_meet_call, MeetingPlatform::GoogleMeet),
    (looks_like_zoom_web_call, MeetingPlatform::Zoom),
    (looks_like_teams_web_call, MeetingPlatform::Teams),
];

/// Zoom's macOS process/owner name — stable across the 2024 "Zoom Workplace" rebrand (the
/// underlying bundle id didn't change, only UI branding). `"Zoom Meeting"` as the in-call
/// window's exact title is a long-standing, widely-referenced convention (distinct from the
/// main app window, which shows "Zoom Workplace" or the account name) — not empirically
/// verified against a real live Zoom call in this session, unlike the Meet pattern above.
#[cfg(target_os = "macos")]
fn looks_like_zoom_native_call(title: &str) -> bool {
    title == "Zoom Meeting"
}

/// Teams' owner name and in-call title are genuinely less certain than Zoom's — "classic" Teams
/// and the 2023+ rewritten client ("new Teams") may differ, and Microsoft has changed both
/// across versions. This is a best-effort starting guess; `scan_for_active_meeting` logs any
/// unrecognized owner name it sees so the real values can be captured from a live Teams call
/// and this tuned afterward, the same way the Meet title format was discovered.
#[cfg(target_os = "macos")]
fn looks_like_teams_native_call(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.contains("meeting in progress") || lower == "microsoft teams"
}

/// Native (non-browser) meeting app owner names and their in-call title predicate.
#[cfg(target_os = "macos")]
const NATIVE_APP_RULES: &[(&str, fn(&str) -> bool, MeetingPlatform)] = &[
    ("zoom.us", looks_like_zoom_native_call, MeetingPlatform::Zoom),
    ("Microsoft Teams", looks_like_teams_native_call, MeetingPlatform::Teams),
    ("MSTeams", looks_like_teams_native_call, MeetingPlatform::Teams),
    ("Teams", looks_like_teams_native_call, MeetingPlatform::Teams),
];

/// Scans on-screen windows for a title/owner pattern matching an active call on any known
/// platform. Requires the real macOS Screen Recording permission (not the Core Audio "Audio
/// Capture" permission this app already requests elsewhere) — without it, CGWindowListCopyWindowInfo
/// returns window entries with no `kCGWindowName`, so this silently sees nothing and returns
/// `None` rather than erroring.
#[cfg(target_os = "macos")]
pub fn scan_for_active_meeting() -> Option<MeetingPlatform> {
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::string::{CFString, CFStringRef};
    use core_graphics::window::{
        kCGNullWindowID, kCGWindowLayer, kCGWindowListExcludeDesktopElements,
        kCGWindowListOptionOnScreenOnly, kCGWindowName, kCGWindowOwnerName,
        CGWindowListCopyWindowInfo,
    };
    use std::os::raw::c_void;

    // Reads a CFString value out of an untyped (void*, void*) dictionary by a known CFStringRef
    // key. Dictionary entries from CGWindowListCopyWindowInfo aren't independently retained, so
    // any string pulled out is re-wrapped with `wrap_under_get_rule` (borrow + retain) rather
    // than treated as owned.
    unsafe fn string_value(
        dict: &CFDictionary<*const c_void, *const c_void>,
        key: CFStringRef,
    ) -> Option<String> {
        dict.find(key as *const c_void)
            .map(|value_ptr| CFString::wrap_under_get_rule(*value_ptr as CFStringRef).to_string())
    }

    // Reads the integer window layer (0 = a normal application window; nonzero covers tooltips,
    // menu-bar extras, panels, etc.) — used to skip obvious non-meeting-window noise like a
    // browser's find-in-page bar or a native app's notification popup.
    unsafe fn layer_value(
        dict: &CFDictionary<*const c_void, *const c_void>,
        key: CFStringRef,
    ) -> Option<i64> {
        dict.find(key as *const c_void).and_then(|value_ptr| {
            CFType::wrap_under_get_rule(*value_ptr as CFTypeRef)
                .downcast::<CFNumber>()
                .and_then(|n| n.to_i64())
        })
    }

    let array_ref = unsafe {
        CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        )
    };
    if array_ref.is_null() {
        return None;
    }
    let windows: CFArray<CFType> = unsafe { TCFType::wrap_under_create_rule(array_ref) };

    for item in windows.iter() {
        let Some(dict) = item.downcast::<CFDictionary<*const c_void, *const c_void>>() else {
            continue;
        };

        if unsafe { layer_value(&dict, kCGWindowLayer) } != Some(0) {
            continue;
        }

        let owner_name = unsafe { string_value(&dict, kCGWindowOwnerName) };
        let Some(owner_name) = owner_name else {
            continue;
        };

        let window_title = unsafe { string_value(&dict, kCGWindowName) };
        log::debug!(
            "[meet-detect] window: owner={:?} title={:?}",
            owner_name,
            window_title
        );

        if BROWSER_OWNER_NAMES.iter().any(|b| *b == owner_name) {
            if let Some(title) = &window_title {
                for (predicate, platform) in BROWSER_RULES {
                    if predicate(title) {
                        return Some(*platform);
                    }
                }
            }
            continue;
        }

        if let Some((_, predicate, platform)) = NATIVE_APP_RULES
            .iter()
            .find(|(name, _, _)| *name == owner_name)
        {
            if let Some(title) = &window_title {
                if predicate(title) {
                    return Some(*platform);
                }
            }
            continue;
        }
    }

    None
}

#[cfg(not(target_os = "macos"))]
pub fn scan_for_active_meeting() -> Option<MeetingPlatform> {
    // Auto-detect is macOS-only in this iteration; the settings toggle is a no-op elsewhere.
    None
}
