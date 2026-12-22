# TouchDeck

[한국어](README.md)

An **ultra-lightweight Stream Deck alternative launcher** for Windows touch monitors and desktops.
It runs as a **single native app (Tauri v2 + Rust)** with no web server, SQLite database or separate agent, and stays quietly in the system tray.

![TouchDeck Preview](docs/preview.png)

---

## Features

- **One-step drag-and-drop registration & URL favicons**
  - Drop a desktop shortcut (`.lnk`), an executable (`.exe`, `.cmd`, `.bat`, `.vbs`), a folder or a `.url` file onto an empty slot, and its target path, arguments and working directory are resolved automatically.
  - Extracts **256×256 high-resolution icons** through the Windows `IShellLinkW` + `SHIL_JUMBO` APIs and saves them as PNG.
  - Web URL buttons can fetch and use the site's high-resolution **favicon** automatically.
  - Dropping an image file (`.png`, `.jpg`, `.webp`, `.ico`) onto an existing button replaces its icon immediately.
- **Focus preservation (`WS_EX_NOACTIVATE`) & control of running windows**
  - Tapping a button runs its command without stealing focus from your main window (game, editor or browser).
  - Apps that are already running show a **running indicator dot** in the button's top-left corner; tapping restores them from minimized (`SW_RESTORE`) and brings them to the front (optionally, tapping again minimizes them).
  - For windowless CLI tools and scripts, turning on **Don't wait for window (run immediately)** on an app tile skips window tracking and the 8-second duplicate-launch wait so it can be triggered again immediately.
  - Explorer folders reuse an already open window for the same path through `IShellWindows` instead of opening a duplicate.
  - For apps that update into versioned folders (`app-*`), the newest version folder is found automatically.
- **Stream Deck basics & widget tiles**
  - **Button vault & preset drawer**: drag the built-in media, volume, Discord and widget buttons out of the drawer only when you need them, and park buttons you are not using in the vault.
  - **Two-way Discord RPC integration**: syncs and controls microphone mute and deafen state in real time through the local pipe (`discord-ipc-0`) and OAuth2 authorization.
  - **Volume / microphone mute**: speaker volume and mute (`%` / `MUTE` badge), microphone mute toggle (`MIC ON` / `MIC OFF`)
  - **Audio output switching**: cycle through or pick the active output device (speakers ↔ headset, etc.) with one tap
  - **Media control & now playing (SMTC)**: play/pause, next/previous track, stop, and the title of the track currently playing
  - **Hotkey recording & multi-actions**: a recorder that stores the keys you press (including `F13`-`F24`, `PrintScreen` and the numpad; keys that can't be sent are reported when you save) and multi-step sequences with delays
  - **Info tiles**: live clock, a **hardware tile (basic source: CPU usage/clock, RAM, GPU usage/temperature/clock/VRAM)**, and a now-playing widget
  - **Stock quote tiles**: show the current price and the change against the previous close for Korean (KRX) and US (NASDAQ / NYSE / NYSE American) stocks, major indices and futures, won exchange rates, WTI crude oil, Bitcoin and Ethereum, with no brokerage account or key. See [details below](#stock-quote-tiles).
  - **LHM and manual sources of the hardware tile**: show up to 4 values from the local web server of a program running on the same PC (e.g. the CPU temperature from LHM) on one tile. See [details below](#hardware-tile-lhm-and-manual-sources).
  - **Multiple pages**: swipe left and right by touch or mouse, page buttons, copy or move buttons between pages
  - **Tile folders (sub-pages)**: put a group of tiles inside one tile and tap it to go in. Folders can hold folders several levels deep; the back button and the path in the footer lead back out. See [below](#tile-folders).
- **Design & layout customization**
  - Columns and rows (`2×1` to `10×8`), slot size (`76px` to `180px`), gap, corner radius, font size scaled to slot size, and rounded icon masking
  - Panel background: **solid color + opacity / gradient / custom background image (blur and dim controls)**
  - Three button styles (**solid / translucent glass / transparent + shadow**), corner badges and a top accent color
  - **Edit mode**: move and swap buttons by mouse or touch drag
  - **Button editor**: a preview on top and **Action · Data · Shown items · Look · Manage** tabs, showing only the tabs a tile needs. Actions are picked from type cards; copy, move, store and delete sit on the **Manage** tab, and unsaved changes are saved along with a copy, move or store.
- **Tray management, automatic updates & window stability**
  - **GitHub automatic updates**: checks the latest `ForUltraplayer/TouchDeck` release at startup; when a new version is found, Settings offers one-click download, replacement and restart.
  - Stays off the taskbar (`skipTaskbar`) and is managed from the system tray icon (show/hide/settings/quit).
  - Corrects off-screen positions when the multi-monitor layout changes, and offers a guard against `Win+D` (show desktop).
  - Put a `data/` folder (or `portable.flag`) next to the executable to run in portable mode: copy the folder to another PC and the same settings and icons come along. Discord integration data, however, is encrypted for the current Windows user (DPAPI), so Discord has to be authorized again on another PC or account.
  - Can register or unregister itself as a Windows startup program.

---

## Stock quote tiles

> **Bitcoin and Ethereum come from Upbit's official public API (no key), Nasdaq 100 futures and WTI from Yahoo Finance's public chart API, and every other quote from Naver Finance's unofficial API.** The Naver and Yahoo APIs are not official, so they may stop or change format without notice; the tile then shows `Quote format changed` or `Quote server error`.

- Take the **Stock quote** tile out of the preset drawer, or change an info tile's type to **Stock / index / FX / crypto quote**, and pick the symbol. Type at least 2 characters of a name or ticker (e.g. `Samsung` in Korean, `NVDA`, `AAPL`) into **Search** and pick a result, or set the market and symbol by hand: a 6-digit code for Korean stocks (e.g. `005930`), or the exchange and ticker for US stocks (e.g. NASDAQ `AAPL`).
- Search only lists symbols a tile can show. Some US symbols whose Naver code differs from the ticker (e.g. `BRK.B`, NYSE Arca ETFs with a `.K` suffix) are left out.
- Indices, futures, exchange rates and crypto are picked from the **Index / futures / FX / crypto** list: KOSPI, KOSDAQ, KOSPI 200 futures (nearest month), NASDAQ Composite, S&P 500, Dow Jones, USD/KRW, JPY/KRW (per 100 yen), Nasdaq 100 futures, WTI crude oil, Bitcoin and Ethereum. Searching for other coins is not supported.
- Exchange rates are Hana Bank's posted rates. Indices and futures are shown in points (pt), exchange rates and crypto in won, and WTI in dollars per barrel ($/bbl).
- Naver no longer serves CME Group quotes without a login, so Nasdaq 100 futures and WTI come from Yahoo Finance's continuous front-month quotes (`NQ=F`, `CL=F`). Existing tile settings keep working, and the change is against the previous settlement Yahoo gives. They count as delayed quotes, so the tile says `10 min delayed`, and they are fetched once a minute even during market hours.
- The daily change of crypto is against Upbit's reference price at 00:00 UTC (09:00 KST).
- Quotes are refreshed every 10 seconds during market hours and every 30 minutes outside them. Market hours are the following, plus 10 minutes to pick up the closing price; market holidays are not detected.
  - Korean stocks 08:00-20:00 (including the Nextrade pre- and after-market; ETFs too), Korean indices 09:00-15:30, KOSPI 200 futures 08:45-15:45 (the night session counts as closed), exchange rates 09:00 to 02:00 the next day (KST)
  - US stocks Sunday 21:00 to Friday 20:00 US Eastern, except 20:00-21:00 daily (overnight 21:00-04:00, pre-market 04:00-09:30, regular 09:30-16:00, after-market 16:00-20:00); US indices, regular session 09:30-16:00
  - Nasdaq 100 futures and WTI, Sunday 17:00 to Friday 16:00 US Central, with a daily break 16:00-17:00
  - Crypto counts as always open and is fetched every 10 seconds (within Upbit's limit of 10 requests per second per IP; both coins in one request)
  - Korean stocks, indices, KOSPI 200 futures and exchange rates count as open on weekdays only (US stocks follow the Sunday evening to Friday range above)
- After consecutive failures the retry interval starts at 15 seconds and doubles up to 10 minutes (30 minutes for an unknown symbol); after a failure other than a network error (server error, format change, unknown symbol), Nasdaq 100 futures and WTI wait at least a minute.
- Several tiles with the same symbol share one request, only tiles on the current page are fetched, and fetching stops while the window is hidden in the tray.
- A tile shows the name, current price, change and change rate (up in red, down in blue, as in Korean markets) and the time of the last successful fetch. When a fetch fails, the last good value stays and the tile tells apart `Symbol not found`, `Network error`, `Quote server error` and `Quote format changed`.
- Korean stocks traded on Nextrade show its price and Naver's change during the pre-market (08:00-08:50, its last price kept until KRX opens) and after-market (15:30-20:00), marked `Pre` or `After` next to the fetch time. At other times the tile shows the KRX price.
- US stocks show the price and Naver's change of the overnight (daytime in Korea), pre-market and after-market sessions, marked `Overnight`, `Pre` or `After` next to the fetch time. US indices and futures are not affected.
- Right after a session switch, Naver may leave out the extended-hours price until the new session's first trade. Until then the tile keeps the extended-hours price it got last, with its session mark and fetch time. It goes back to the regular price once the regular session opens with a newer trade, or 12 hours after that extended-hours trade. A restart drops the kept price.
- If Naver sends a session value this app does not know (one Nasdaq's 23-hour trading may add, say), the tile still shows that session's price, marked `Ext.`

---

## Hardware tile: LHM and manual sources

> **Since 0.3.6 the basic source of the hardware tile no longer has a CPU temperature item.** CPU temperature is shown by the **LHM** source of the hardware tile (the LibreHardwareMonitor web server). On existing tiles the CPU temperature item shows `→LHM`, and the basic source no longer offers it.

- Pick the **Hardware** card on the editor's **Action** tab, then pick a source on the **Data** tab. **Basic (no install)** is the existing hardware monitor (CPU, RAM, GPU usage and more), **LHM** gives every sensor including temperatures and fans, and **Manual (advanced)** reads a URL value. Switching to the basic source while items are set removes them, so the editor asks first. A tile shows up to 4 items; on the **Shown items** tab each item gets a label (up to 24 characters), unit, digits shown and title color (picked from the color button), and each tile a refresh interval (2.5, 5, 10 or 30 seconds). Reorder items by dragging the handle on the left (touch or mouse) or with the up and down buttons.
- **Automatic value colors**: hardware tile values show green, yellow or red by state. Usage (`%`) turns yellow at 70 % and red at 90 %; temperatures (`°C`) turn yellow at 70 °C and red at 85 °C. When LHM reports a device's own temperature limits (`High Limit` and `Critical High Limit` on DDR5 memory, `Warning Temperature` and `Critical Temperature` on NVMe drives), that device's temperatures use them instead. Values without a threshold, such as voltage, power, clock and fan speed, use a neutral color. The color picked for an item applies to its title, which is grey when none is picked. Basic source tiles pick item title colors with **Metric title color** on the **Look** tab.
- **LHM** source: needs LHM (LibreHardwareMonitor) 0.9.6 or later. Unfold **Connection setup** on the Data tab, turn on the web server following the setup steps, then press **Check connection** and pick items from the sensor list on the Data tab, using search, the type filter and the device tabs. Each device tab shows how many items are picked from it, and **Expand** opens the list at the editor's full height. Once the connection is OK, **Connection setup** folds away and a one-line status remains.
  1. Run LHM and turn on Remote Web Server → Run. The default address is `http://127.0.0.1:8085`.
  2. After changing settings, quit LHM with File → Exit and start it again. If it is killed, the changed settings are not saved.
  3. To keep other PCs out, press **Block other PCs** under **Firewall** in **Connection setup** and approve the Windows admin prompt.
- **Warning: the LHM 0.9.6 web server cannot be limited to 127.0.0.1 and listens on every network address of this PC.** **Block other PCs** adds an inbound TCP block rule for the port of the current address (e.g. `TouchDeck - Block LHM web server (TCP 8085)`), and adds nothing if a rule with that name is already there. The rule wins over a firewall allow given to LHM on its first run, and **Unblock** deletes only the rule with that name. The firewall block only stops access from other PCs, so TouchDeck reading on the same PC is not affected.
- LHM 0.9.6 breaks its web server login when it starts again ([LHM issue #1552](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/issues/1552)), so using a login is not recommended. The login form is folded under **Web server login (advanced)** in **Connection setup**; when the connection check shows `Login required`, **Open login** unfolds it.
- **Manual (advanced)**: enter an `http://` address and a JSON Pointer (e.g. `/value`) to read a number, string or true/false value.
- Only `http://` addresses on `127.0.0.1`, `localhost` or `[::1]` are allowed. TouchDeck sends GET only, follows no redirects and uses no proxy. A request fails if it does not connect within 0.5 seconds, does not finish within 1 second, or returns more than 1 MiB. `localhost` tries IPv6 (`::1`) first, so enter `127.0.0.1` for a server that listens on IPv4 only.
- Several tiles with the same address share one request. After a failure TouchDeck retries after 5, 10, 20 and then every 30 seconds, and stops requesting 20 seconds after the tile leaves the screen. A missing sensor or an address that does not answer does not slow the other items, and a shorter refresh interval or a saved web server login requests again at once. The TouchDeck backend extracts the value from the JSON and passes only the value to the screen.
- Instead of a value, a tile can show `No response` (no server or timeout), `Not found` (the server answered but has no value), `Bad format` (not JSON or an HTTP error), a key icon and `Login` (web server login missing or wrong, HTTP 401 or 403; the key alone on a narrow tile) or `Needs review`. Hover over the icon to see the cause.
- LHM and manual tiles in an imported config start as `Needs review` and send no request until you review the addresses on the editor's **Data** tab and allow them. The LHM web server also accepts fan control changes and min/max resets through GET requests, so always check the addresses in a config someone else gave you. Items picked from the sensor list only create read addresses.
- The web server login is stored in a separate file (`data_secrets.dat`), not in the config file, encrypted for the current Windows user (DPAPI), so it has to be entered again on another PC or account.

---

## Tile folders

A tile folder holds a group of tiles inside one tile. Keep frequent tiles and info tiles on the page and put occasional ones in folders, so one screen goes further.

| Item | Behavior |
|---|---|
| Create | In edit mode, tap an empty slot and pick the **Tile folder** card on the **Action** tab. This is not **Open folder in Explorer**, which opens a folder in Windows Explorer |
| Open | Tap the folder tile. In edit mode, use **Save and open folder** in the folder's editor or **Open tile folder** in the right-click menu |
| Go back | The **Back** button in the footer, a name in the path (page › folder › …), or a swipe to the right inside the folder. Pages do not turn inside a folder |
| Move tiles | Pick another page or folder in the copy and move list on the editor's **Manage** tab, or in edit mode drag a tile onto the footer's back button or a name in the path to move it up to that level. Going through the vault works too |
| What moves along | Copying, moving, sending to the vault or deleting a folder takes every tile inside with it. Deleting a folder that holds tiles asks first |
| Depth | Folders can hold folders several levels deep. At the deepest allowed level, making a folder and moving a folder there are turned off, with the reason shown under the editor card and the vault item |
| Slots | Same columns × rows as a page. A folder has no pages of its own; split a full folder into subfolders |
| Info tiles | Tiles in a closed folder are not polled; opening the folder polls them at once |

- When a config file holds folders nested deeper than allowed, the extra folders move to the vault with every tile inside them.
- Opening a config with tile folders in 0.3.5 or earlier fails to read it and resets the settings to defaults (the original file stays as `config.json.corrupt-<time>`). 0.3.6 shows folder tiles as unsupported and cannot show the tiles inside, but keeps their contents. Export your settings before going back to an older version.

---

## Native CLI (`touchdeck-cli`) & live hot-reload

TouchDeck includes a native Rust CLI (`touchdeck-cli`) for agents and scripts to inspect, validate and edit `config.json` safely, along with live hot-reload in the running GUI.

- **Executable locations**:
  - NSIS installer: `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe` (installed alongside `touchdeck.exe`)
  - Portable ZIP: `<portable-dir>\touchdeck-cli.exe` (bundled alongside `TouchDeck.exe` and `portable.flag`)
  - Standalone CLI / source build: `TouchDeckCLI-<version>-windows-x64.exe` from Releases, or `cd src-tauri && cargo build --release --bin touchdeck-cli` (`src-tauri/target/release/touchdeck-cli.exe`)
- **Commands**: `config path|show|validate|init|set`, `page list|add|rename|remove|move|set-active`, `tile list|get|add|update|remove|move|swap` (supports nested `--folder`), `icon set|clear`, `backup list|create|restore`
- **Safety**: global `--json` output with exit codes `0`-`5`, `--config <path>` isolation, `--dry-run` preview on mutations, atomic temp-file replacement, rotating backups in `backups/` (keeps the latest 30 automatic backups) and DPAPI Discord secret preservation
- **Live hot-reload**: the running TouchDeck window watches `config.json` with a 150 ms debounce, suppresses self-saves and identical semantic payloads to avoid save loops, and ignores invalid JSON while keeping the current UI state intact
- **Agent guide**: full command reference, option tables and runnable examples live in [`skills/touchdeck-cli/SKILL.md`](skills/touchdeck-cli/SKILL.md)

## Installation and removal

Download it from the [releases page](https://github.com/ForUltraplayer/TouchDeck/releases/latest).

| File | Purpose |
|---|---|
| `TouchDeck-<version>-windows-x64-setup.exe` | **Installer (recommended)**. Installs both `touchdeck.exe` and `touchdeck-cli.exe` into `%LOCALAPPDATA%\TouchDeck` and creates Start menu and desktop shortcuts. |
| `TouchDeck-<version>-windows-x64-portable.zip` | Portable build. Includes `TouchDeck.exe`, `touchdeck-cli.exe` and `portable.flag`; settings are stored in `data/` inside the extracted folder. |
| `TouchDeck-<version>-windows-x64.exe` | Single executable. This is the file the in-app updater downloads; if you run it directly, it is the program itself, so do not delete it. |
| `TouchDeckCLI-<version>-windows-x64.exe` | Standalone CLI executable for editing `config.json` from agents or scripts without the installer or portable ZIP. |
| `SHA256SUMS` | SHA-256 hashes of the files above. The in-app updater replaces the app only after the downloaded executable matches this file. |

- **Removal**: uninstall TouchDeck from Windows Settings > **Apps > Installed apps** (or Control Panel > Uninstall a program). Its startup registration is removed as well.
- Button settings and icons remain in `%APPDATA%\TouchDeck`. Delete that folder manually to remove them completely.

---

## Tech stack

| Area | Technology |
|---|---|
| Desktop runtime | [Tauri v2](https://v2.tauri.app/) (Windows WebView2) |
| Backend / Win32 | Rust (`windows` crate, `image`, `serde`) |
| Frontend | React 19, TypeScript, Vite, `lucide-react` |

---

## Building and running (Windows)

### Prerequisites
- Node.js 18+
- Rust (`rustup`)
- Visual Studio Build Tools (Desktop development with C++)
- Microsoft Edge WebView2 Runtime (built into Windows 10/11)

### Development run
```bash
npm install
npm run tauri dev
```

### Building the installer and the single executable
```bash
npm run tauri build
```
After the build, the installer is in `src-tauri/target/release/bundle/nsis/` and the single executable is `src-tauri/target/release/touchdeck.exe` (add `-- --no-bundle` to build only the executable).
You can place the executable in any folder and run it directly.
Create a `data/` directory in the same folder, or press **"Switch to portable mode"** in Settings, to store the settings (`config.json`) and icons (`assets/`) locally.

---

## Folder structure

```text
TouchDeck/
├── src/                        # React + TypeScript UI
│   ├── App.tsx                 # Panel, drag and drop, page switching, window size sync
│   ├── editorTabs.ts           # Editor tabs and the action card list
│   ├── deckFolder.ts           # Tile folder paths, moves and depth checks
│   └── components/
│       ├── ButtonTile.tsx      # Tile rendering and touch/pointer drag
│       ├── ButtonEditorModal.tsx  # Button editor (preview, tabs, action cards)
│       └── SettingsDrawer.tsx
├── skills/
│   └── touchdeck-cli/
│       └── SKILL.md            # Agent instructions for touchdeck-cli
└── src-tauri/src/              # Rust Win32 native backend
    ├── bin/
    │   └── touchdeck_cli.rs    # touchdeck-cli console binary entrypoint
    ├── cli/                    # CLI parser, CRUD, backup rotation, validation and tests
    ├── config.rs               # Config load/save and portable path handling
    ├── watcher.rs              # External config.json watcher for live hot-reload
    ├── win_shell.rs            # .lnk/.url resolution and 256px Jumbo icon extraction
    ├── win_focus.rs            # Window restore and foreground activation, Explorer de-duplication
    ├── win_media.rs            # Core Audio volume control, media keys, hotkeys
    ├── win_window.rs           # Startup shortcut management
    ├── net.rs                  # WinHTTP GET (timeouts, response size cap, redirect and proxy settings)
    ├── data.rs                 # Data tile fetching, cache and retries, and data source (sources/) interpretation
    ├── stock.rs                # Stock, index, FX and crypto quotes (Naver Finance, Yahoo Finance, Upbit), symbol search and fetch schedule
    └── lib.rs                  # Tauri commands and system tray
```
