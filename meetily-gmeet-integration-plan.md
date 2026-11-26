# Goal: Google Meet Integration for Meetily

## Objective
Auto-capture, transcribe, and summarize every Google Meet call without manual start/stop, using Meetily Pro ($120/yr) as the base + custom glue code for what Pro doesn't ship yet.

---

## What Pro Gives You Out of the Box

| Pro Feature | Role in Meet Integration |
|---|---|
| **Auto-detect meetings** | Detects an active meeting locally (process/window/audio signature) and starts recording without a manual click. This is your trigger mechanism — no Meet API needed for basic auto-start. |
| **Enhanced accuracy models** | Better transcription for Meet's compressed WebRTC audio (already lossy vs. Zoom/Teams local audio in some cases). |
| **Custom AI model connector (BYOK)** | Plug in Claude/GPT/Gemini for summaries. Needed for Step 4 below. |
| **Custom summary templates** | Standardize Meet meeting notes format (agenda, attendees, action items). |
| **Advanced exports (PDF/DOCX/Markdown)** | Push finished notes into Drive, Notion, wherever. |
| **Search & replace in transcripts** | Cleanup pass before export. |
| **Windows GPU support** | Only relevant if you're on Windows — speeds up local transcription. |

**Gap:** Calendar integration is listed **"Soon"** even on Pro — not shipped. So there's no native way to pull a Meet link from your calendar and pre-tag the meeting. That's the piece you build.

---

## Phase 1 — Baseline (Day 0, zero code)
- Install Meetily Pro, activate license.
- Enable **Auto-detect meetings**.
- Join Meet in browser as normal.
- Confirm Meetily auto-starts on system audio activity, auto-stops on silence/exit.
- **Outcome:** passive, bot-free recording + transcript + summary. No participant list, no Meet metadata, no calendar link.

## Phase 2 — Metadata Enrichment (build this)
Auto-detect gives you *a* recording, not *which* Meet call it was. Close that gap:

```
Google Calendar API (list events with conferenceData.entryPoints)
        ↓ poll every N minutes, or push notification via watch()
Match event time window ↔ Meetily recording timestamp
        ↓
Write meeting title, attendee list, conferenceId
        ↓ into Meetily's local DB / recording metadata (check backend/ schema)
```

- Scopes needed: `calendar.readonly` (or `calendar.events.readonly`)
- No Meet-specific API call required yet — Calendar event data alone gives title + Meet link + invitees.
- This replaces "Calendar integration (Soon)" with a thin script you own until Zackriya ships it natively.

## Phase 3 — Post-Meeting Enrichment (optional, needs Meet API)
If you want participant join/leave times, duration accuracy, or recording-conflict detection from Google's side (not just your local capture):

- Google Meet REST API — `conferenceRecords.get`, `conferenceRecords.participants.list`
- Scope: `meetings.space.readonly`
- Requires Google Workspace admin/service account setup (consumer Gmail accounts have limited Meet API access — verify your account type first)
- Merge this data into the same metadata record from Phase 2.

**Not possible regardless of plan or build effort:** an actual bot joining the call as a visible participant. Google doesn't expose a public bot-join API. Meetily's model (system-audio capture) is the workaround, not a limitation you can code around.

## Phase 4 — Summaries via BYOK
- Point Meetily's **custom AI model connector** at Claude (or whichever provider).
- Build a **custom summary template**: Agenda / Decisions / Action Items / Owner / Due Date — pull attendee names from Phase 2 metadata to auto-populate the template header.

## Phase 5 — Export & Distribution
- Advanced export to Markdown/DOCX.
- Script: on export, push file to Drive folder matching the Calendar event (use the Phase 2 event ID to pick the destination folder).

---

## Effort Estimate

| Phase | Effort | Requires |
|---|---|---|
| 1 | 0 (config only) | Pro license |
| 2 | 1–2 days | Calendar API access, script/cron or webhook, DB write access to Meetily |
| 3 | 1–2 days | Meet API access (Workspace admin likely required) |
| 4 | few hours | Pro BYOK connector, template config |
| 5 | few hours | Drive API, export hook |

**Total: ~1 week of glue code on top of Pro**, assuming backend API surface in `backend/` supports external metadata writes. Confirm that before committing — if the local DB isn't writable/extendable, Phase 2/3 need a different attach point (e.g., sidecar SQLite table joined at export time instead of native fields).

---

## Open Questions Before Starting
1. Is your Google account Workspace or consumer? Determines Meet API availability (Phase 3 may be blocked on consumer accounts).
2. Does `backend/` expose a REST/CLI hook to inject metadata into an existing recording, or only at creation time?
3. Do you need Phase 3 at all, or does Calendar-only metadata (Phase 2) satisfy the use case?
