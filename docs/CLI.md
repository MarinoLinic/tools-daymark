# Daymark CLI

The console executable ships beside Daymark. It returns one JSON value on stdout for a successful command, diagnostics on stderr, and a nonzero exit code on failure. `--help` prints the command summary.

```powershell
$dm = Join-Path $env:LOCALAPPDATA 'Programs\Daymark\daymark-cli.exe'
& $dm status
& $dm months
& $dm schema --month 2026-11
& $dm rows --month 2026-11 --search 'browser' --limit 20
& $dm report --from 2026-11-01 --to 2026-11-07 --chart apps
& $dm usage --from 2026-11-01 --to 2026-11-07 --group Apps
```

Choose an available month from `months`. `rows` returns raw persisted fields, the friendly app name, and the current classification. Use `next_offset` for the next page. Results may contain private history. When the user asks for a time summary, use `report` or `usage` and request individual titles only when needed. Report issues listed under `warnings` before using incomplete totals.

## Copy or move dates

```powershell
$copy = & $dm export --from 2026-11-01 --to 2026-11-03 --dest 'D:\Daymark Archives' | ConvertFrom-Json
& $dm remove --from 2026-11-01 --to 2026-11-03 --archive $copy.archive
# With explicit approval for these dates, repeat the command with --confirm.
& $dm archive-add --archive $copy.archive
```

All selected dates are inclusive in the local time zone. Interval endpoints in SQLite are UTC milliseconds with an exclusive end. Exports apply current privacy exclusions. An export includes `activity.sqlite`, `activity.csv`, custom categorization rules, and a README receipt with the covered interval and checksums for all three files. `remove` without `--confirm` verifies the supplied archive without changing the database. Confirmed removal also requires an acknowledgment from the running collector and rechecks the source against the archive. Excluded activity stays in the source database. Reconnect archives using `archive-add` and include them in aggregates with `--archives`. `archive-remove` disconnects the folder. Optional background Spotify totals live in a separate store.

Confirmed removal compares every clipped record, including its ID and YouTube metadata, before deleting anything and again inside each monthly transaction. Overlapping records that the export would trim or omit block removal.

On success, confirmed removal includes a `removal` object on stdout. If a monthly transaction, compaction, or subsequent pause release fails, the command exits nonzero and writes JSON with `error` and `removal` to stderr. The report lists UTC months in `committed_months`, `pending_months`, and `compaction_failures`. A month whose compaction failed is already committed. Keep the original archive. After a partial removal, export and verify the remaining records separately before confirming another removal.

## Settings and collection

```powershell
& $dm settings
& $dm rules
& $dm rename --app 'vlc' --name 'VLC media player'
& $dm rule-add --kind Domain --match example.com --category Browsing
& $dm pause --minutes 15
& $dm resume
```

`status` reports `tracking_paused` when a manual pause or archive lease is active, or when a pause file cannot be read or parsed. Check `health.Error` for the cause. The Windows collector must acknowledge the specific archive lease. A manual pause alone cannot authorize removal.

Use `configure --setting NAME --value VALUE` with `StoreTitles`, `ReadDomains`, `BackgroundPlayback`, `YouTubeMetadata`, `LightMode`, `FriendlyApps`, `SkipKnownWebsites`, `SkipSensitiveApps`, or `IdleMinutes`. Values are `true` or `false`, except `IdleMinutes` (1–60). YouTube host permission is managed in your browser. Use an empty name with `rename` to clear an override. `rule-remove --index N` uses the zero-based position in the custom rule list. `rule-add` accepts `--title-domain` on title rules and optional `--keep-active` and `--exclude` flags.

Use `--root DIRECTORY` before the command for fixture or alternate storage. It selects the directory containing `settings.json` and `data/`. Keep concurrent settings changes to one writer. A window already open may need reopening to display CLI changes. Treat settings, archive locations, application paths, and activity records as private. Keep them out of logs, screenshots, issues, and commits.

## Custom SQLite schema

Use the SQL workspace for your own tables, indexes, views, and queries. It writes to `workspace.sqlite` under the chosen local Daymark root. It runs each batch as one transaction and returns up to 200 rows from the latest result. The workspace cannot attach other database files.

```powershell
& $dm sql --statement 'CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, note TEXT NOT NULL);'
& $dm sql --file '.\my-query.sql'
& $dm website-exclude --domain example.com
& $dm website-restore --domain example.com
```

Custom exclusions apply independently of the built-in list. Remove a custom exclusion with `website-restore`. The legacy setting name `SkipAdultSites` still works. Activity row queries accept up to 5,000 results per call.
