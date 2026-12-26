# Daymark

<img src="assets/daymark.svg" width="48" height="48" alt="Daymark hourglass">

Daymark is a local activity tracker for Windows. It records time spent in foreground apps and shows where that time went by hour, app, website, or category. The collector runs in the tray. Open the reporting window when you want to review your time.

![Daymark Overview with fictional activity](docs/screenshots/workspace-overview.png)


## Run Daymark from source

Build the sibling executables with `cargo build --locked --bins`. Use `cargo run --locked --bin daymark` for the desktop and `cargo run --locked --bin daymark-cli -- --help` for reporting and scripting. The Linux and macOS source builds open saved Daymark reports and archives. The live collector, Windows sign-in setup, browser native messaging, and Spotify capture are Windows integrations.

On macOS the default data location is `~/Library/Application Support/Daymark`. On Linux it is `$XDG_DATA_HOME/Daymark`, or `~/.local/share/Daymark` by default. Windows continues to use `%LOCALAPPDATA%/Daymark`. Set `DAYMARK_DATA_DIR` to an absolute directory to open a copied workspace. Use the CLI `--root` option for one-off commands. Keep real databases and exports outside the source checkout.


## Install from source

On 64-bit Windows, install Rust 1.95 or newer and the Visual Studio Build Tools with the **Desktop development with C++** workload and Windows SDK. Install Git if you want a checkout you can update.

```powershell
git clone https://github.com/MarinoLinic/tools-daymark.git
cd tools-daymark
.\install.ps1
```

The installer places the app, collector, CLI, and optional native browser host under `%LOCALAPPDATA%\Programs\Daymark`. It starts the collector and creates Windows shortcuts. Use **Daymark** from Desktop or Start, or open **Daymark.lnk** in the project folder. These shortcuts open the installed app directly. The Windows GNU toolchain is also supported when GCC, windres, and ar are on PATH.

## Reports

- **Overview** shows the day's activity by hour and category. Hover a row for a preview or click a chart segment or breakdown row to inspect the underlying activity. Close the inspector with its button or Escape. The Overview chart stays in place.
- **Activity** shows apps, windows, and the chronological timeline. Use a details-cell menu to create a rule from a recorded app, website, or YouTube channel.
- **Usage** expands app, website, and category totals into their component records.
- **Charts** can save a branded PNG. Check the date, category, and labels before sharing it.
- **Categories** controls reporting groups and individual exclusions. **Renames** controls display names. Display names and categories apply to existing reports while preserving recorded fields.

![Renames and app display rules](docs/screenshots/renames.png)

## Database and archives

**Data** reads the active monthly SQLite files. Choose a month, search by app, title, or domain, open a record, or copy its original fields as JSON. Choose up to 5,000 records per page. Ctrl+F focuses the search for the selected month, and you can keep typing while an earlier search loads. Click anywhere on a row to inspect its original saved fields. The activity schema is available on the same page. **SQL workspace** runs your own schema and queries in a separate local SQLite file.

**Archives** lets you choose an inclusive range of local calendar days and a destination. **Copy dates to archive** creates a SQLite and CSV copy of activity that passes the current privacy exclusions. **Move dates to archive** does the same, then asks whether to remove the backed-up intervals from the working database. Daymark checks the archive and rechecks the source before removal. Excluded records and portions outside the selected dates stay in the working database. Connect an exported folder again under **Archives** to include its activity in reports. The CSV is also suitable for a spreadsheet.

Copies use the report timeline, which trims overlapping records. Daymark blocks removal if that would shorten or omit any selected record, or if an ID or recorded field has changed. Each UTC month commits separately. If a move stops, keep the archive and check which months were removed, which are pending, and whether compaction failed. A compaction failure leaves that month's removal in effect.

![Daymark Data with fictional raw records](docs/screenshots/database.png)

![The SQL workspace with a fictional schema](docs/screenshots/sql-workspace.png)

## Privacy

Activity lives under `%LOCALAPPDATA%\Daymark`. Daymark has no account, telemetry, or cloud sync. The collector stores foreground app names and interval times, with optional window titles and browser domains. It records a browser domain when it can read the supported browser's address bar. It does not save full browser addresses. Settings can skip known sensitive websites, including adult sites and password vaults, plus password manager apps and security prompts. Add or remove your own website exclusions in Settings. Domain exclusions depend on detecting the domain and do not cover every website or browser. When that privacy setting is on, recognized browser activity without a detected domain records the app without its window title. Pause tracking when you need a complete break in collection. Changing a rule does not delete saved activity. Raw data and exports can contain personal titles, paths, and website information.

![Tracking, privacy, and appearance controls](docs/screenshots/settings.png)

Desktop exports and confirmed removals use a separate pause that expires after two minutes. An indefinite manual pause stays in effect even if the operation crashes. If Daymark cannot read or parse a pause file, it suspends tracking and reports the error. Update the collector together with the desktop and CLI so it can acknowledge archive pauses.

The optional browser companion adds uploader, video length, loop status, and observed restarts to foreground YouTube activity. It takes two opt-ins, one in Daymark and one in your browser. See the [browser setup and compatibility guide](browser-extension/README.md).

## Command line

`daymark-cli.exe` can read settings and rules, inspect SQLite records, aggregate reports, export or move dates, and pause or resume tracking without launching the window. See [CLI and automation](docs/CLI.md) and [contributor guidance](AGENTS.md).

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

Run `cargo run --locked --bin daymark -- --workspace-review <new-folder>` for fictional renders and pointer/keyboard replay. See [development and validation](docs/DEVELOPMENT.md) for isolated data, the collector, and release checks.

GitHub Actions runs rustfmt in a parallel job. The Windows, macOS, and Linux jobs run Clippy and the CLI tests, including synthetic archive and time aggregation checks.

[MITNC-1.0](LICENSE)
