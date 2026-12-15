# Daymark

Desktop + optional Chromium extension (`README.md`, `docs/DEVELOPMENT.md`, `docs/CLI.md`, `browser-extension/README.md`). Windows shortcuts open the GUI directly; keep builds in `install.ps1` and the collector/CLI/host separate from daily GUI launch.

## Privacy & storage (Public GitHub repo)

- Treat all committed files as public: review staged names/diffs before every push. Keep real DBs, exports, local settings, rename/exclusion rules, activity identifiers, real screenshots, credentials, and machine paths out of Git; use fictional fixtures.
- Runtime data lives in `%LOCALAPPDATA%/Daymark` (use `.local/` or external review dirs for scratch/fixtures; never push recovery bundles or object stores).

## Collector, classification & data invariants

- **Foreground & YouTube extension:** `Data` reads original activity schema; keep editable filter separate from applied query so background results never steal focus. Media sites/players (VLC/MPC) stay active while foreground without input; idle/locked records hold no app/title/domain/path; exclusions win. Opt-in YouTube extension requires matching foreground window + transient video ID and logs only uploader name/ID, length, and repeat flags (playback restarts ≠ loop switch).
- **Categories & rules:** Background Spotify playback stays off by default in its separate monthly store outside foreground totals/removals. YouTube defaults to **Browsing** (never Entertainment); fold notification counts in Usage while preserving raw titles in Timeline/Activity. Project64, Steam games, and installed PC ports stay in **Games**. Preserve custom-rule precedence.
- **Time, exports & deletions:** Use UTC endpoints for stored intervals, monotonic clock only for discontinuities, UTC monthly rotation, and inclusive local days for date filters. Exports include SQLite + CSV + custom rules + checksum. Range deletion requires verified archive integrity, confirmation, rechecked unchanged source, preserved boundary halves, and compaction; collection pauses use an expiring lease. Keep view generations independent of source revisions so filter changes reuse completed reads.

## UI, charts & verification

- Open reporting UI maximized (fit Windows work area; don't force `1000x680` min on smaller displays). One category palette function across labels/cards/charts/PNG exports (Browsing yellow, Utilities blue, Entertainment pink; light/dark aware). Usage hierarchy filters must hide items without erasing parent totals.
- Immediate hover/scroll across workspace; brief dwell on Overview card (immediate on keyboard/warm handoff); bounded motion honoring Windows reduced-motion; keep Overview breakdown lane width fixed across transitions; square corners on stacked segments; click drill-down on every chart using typed selectors (hour-of-day = that hour across selected days).
- Virtualized `show_rows` height must match exact row allocation (no extra spacing/rubber-banding); test scroll ends on both sizes/themes.
- Keep shutdown checks in `App::logic` (runs while hidden/minimized) and exit-on-close cleanly without leaving mutexes/processes; validate `native-smoke` and `native-lifecycle` before replacing the installed startup collector.
- After engine/archive changes run `cargo test` with clean warnings; prefer offscreen render review (`1240x800` & `1000x680`, dark/light) without taking over foreground windows. Update `README.md` before handoff and verify remote HEAD on push.
