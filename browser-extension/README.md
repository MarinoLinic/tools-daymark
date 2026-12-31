# Daymark for YouTube

<img src="icons/48.png" width="48" height="48" alt="">

An optional browser companion for the Windows Daymark activity tracker. It adds the current YouTube video's uploader, length, loop switch, and observed restart to Daymark's local activity history.

## Extension screens

![YouTube access off](docs/screenshots/youtube-access-off.png)
![Ready state with a fictional native response](docs/screenshots/bridge-connected.png)

The Windows bridge supports Chrome, Edge, Brave, and Chromium. Firefox requires a separate build and bridge registration.

## Install

1. Install [Daymark desktop](../README.md). Its installer includes `daymark-browser-host.exe`.
2. From this folder, run `.\Setup.ps1` to register the local bridge for your Windows account.
3. Open your browser’s extensions page, enable **Developer mode**, and choose **Load unpacked**. Use `chrome://extensions` in Chrome or Chromium, `edge://extensions` in Edge, or `brave://extensions` in Brave. Select the folder containing `manifest.json` and open **Daymark for YouTube** from the extensions menu.
4. In Daymark **Settings**, turn on **Track YouTube video details**. **Read domains from the browser address bar** must also be on. In the extension choose **Allow YouTube access**.
5. Visit a regular YouTube video and use **Check connection** if the tab was already open. **Usage → Apps** shows the channel beneath YouTube. **Activity → Timeline** shows the metadata and offers **Categorize YouTube channel…** from the detail cell's context menu.

Turn off the Daymark setting or use **Remove YouTube access** to stop collecting details. Previously recorded details stay in Daymark's local history.

## Collection

- Only the foreground desktop watch page on `www.youtube.com` is supported. Private windows, Shorts, the homepage, and embedded videos are outside the extension permission or watch-page scope.
- The extension reads the uploader and length from the player response for the current video. A video ID travels in memory through Chromium Native Messaging and the local Windows bridge to match the foreground address. Daymark stores the channel ID and name, length in seconds when available, and two Boolean signals.
- **Loop enabled** reports the native player's loop switch. **Restart observed** records an end-to-start transition or a manual replay after the end. It can't distinguish all manual repeats from automatic loops. Daymark continues to measure foreground activity time, including time spent paused.
- There is no added network request, browser-history lookup, background playback tracking, or storage of video IDs, URLs, playheads, comments, or account identity. Missing or mismatched observations leave the standard Daymark fields available.
- The extension keeps the newest accepted observation and drops delayed replies from a previous focus or permission state. It sends playback changes and focus refreshes. A single metadata retry fills in a missing sample without resending an already accepted one. The native host exits after one request. The local receiver is part of the existing Daymark collector and the separate host never writes the activity database.

## Checks

Run `node --test tests/worker.test.cjs` for deterministic stale-focus, revocation, and duplicate-transfer checks. The popup uses Daymark’s light and dark palette with a fixed status area and keeps keyboard focus during a connection check.

The application should load the extension without YouTube access and require explicit grants on both sides. Browser replay uses an isolated Chromium profile and synthetic watch pages. It tests the initial channel, length, repeat flags, an SPA video change with delayed metadata, and inactive-tab rejection.

For the browser replay, install Playwright in a developer environment and set `PLAYWRIGHT_MODULE` to that module if it isn't on Node's module path. Set `CHROMIUM_EXECUTABLE` to a Chromium-family browser that accepts the development extension flag (such as Playwright Chromium or Brave). Set `DAYMARK_EXTENSION_QA` to a new review folder (for example under `C:/Users/marin/agent-files/trash/project-reviews`), then run `node tests/chromium.cjs`. Set `DAYMARK_BRIDGE_INSTALLED=1` to check the real local host with the Daymark option off. The replay substitutes a synthetic native response when testing the enabled branch and keeps test data out of Daymark's real history.

Setup registers one allowlisted host for your Windows account. Metadata requires an exact foreground address match and may be unavailable when the browser does not expose its address bar.

For a nonstandard Daymark install, pass `-DaymarkDirectory` to `Setup.ps1` with the folder containing `daymark-browser-host.exe`.

[MITNC-1.0](../LICENSE)
