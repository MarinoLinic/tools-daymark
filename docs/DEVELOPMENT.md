# Development and validation

The reporting window, console tool, and background collector use the same models and SQLite store. The Windows native messaging host is installed with the application. It accepts messages from the optional Daymark for YouTube extension in `browser-extension/`. Keep the host identifier, provisioned extension ID, and compatibility with older monthly tables when changing browser metadata.

- `src/collector_windows.rs` samples foreground state and writes monthly intervals. The reporting window can exit while the collector continues.
- `src/model.rs` applies custom and built-in rules. Source identity and display labels have different purposes. Test both when adding an alias.
- `data/category-rules.tsv` contains curated default app and domain keys. Use lowercase identifiers and existing category names. Exclusion lists are separate.
- `src/store.rs` handles compatible SQLite storage, archive copies, and verified date-range removal.
- `src/database.rs` offers bounded, parameterized read-only inspection. `src/bin/cli.rs` implements the console interface.

The automated tests cover time boundaries, chart drill-down, scroll geometry, old-schema access, and archive verification. `--workspace-review` uses fictional rows and saves both themes at two widths. It clicks Close on the Overview inspector and verifies each closing frame against the frozen chart layout. The database UI regression types a new search while the old query is in flight and checks that receiving the first result leaves the draft intact. `--render-review`, `--scroll-review`, and `--native-smoke` can read the active data root. Set `DAYMARK_DATA_DIR` to an isolated absolute directory for captures and smoke tests. Only intended fixture screenshots belong in the repository.

Build the four source binaries with `cargo build --locked --bins`. The CI matrix checks and tests source on Windows, macOS, and Linux. To run it on demand, use **Actions → Rust source checks → Run workflow** on GitHub. Live collection is currently Windows-only. Keep real settings, archives, older repository history, compiler output, and private host review artifacts outside the release tree. The optional browser companion lives in `browser-extension/`. Run its isolated Chromium extension replay when changing the extension or native messaging.
