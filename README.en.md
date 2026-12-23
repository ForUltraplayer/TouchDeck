<p align="center">
  <img src="src-tauri/icons/icon.png" alt="TouchDeck" width="96" height="96">
</p>

<h1 align="center">TouchDeck</h1>

<p align="center">
  <strong>Ultra-lightweight Stream Deck alternative launcher for Windows touch monitors and desktops (Tauri v2 + Rust)</strong>
</p>

<p align="center">
  <a href="https://github.com/ForUltraplayer/TouchDeck/releases/latest"><img src="https://img.shields.io/github/v/release/ForUltraplayer/TouchDeck?label=Release&color=22c55e" alt="Latest Release"></a>
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D4" alt="Windows 10/11 x64">
  <img src="https://img.shields.io/badge/Built%20with-Tauri%20v2%20%C2%B7%20Rust-orange" alt="Tauri v2 · Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License"></a>
</p>

<p align="center">
  <a href="README.md">한국어</a> · English<br>
  <a href="#highlights">Highlights</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#reference">Reference</a> ·
  <a href="#building-from-source">Build</a> ·
  <a href="#license">License</a>
</p>

---

TouchDeck is a single native desktop app (`Tauri v2 + Rust`) for Windows touch monitors and desktops—with no web server, SQLite database, or separate background agent.

It lives quietly in the system tray and covers drag-and-drop app launching, Discord RPC, media/audio controls, hardware and stock quote widgets, nested tile folders, and CLI automation.

![TouchDeck Preview](docs/preview.png)

> [!NOTE]
> **Portable mode & breaking change**: Placing a `data/` folder (or `portable.flag`) next to the executable keeps settings and icons portable across PCs, but **Discord integration tokens and local web server logins (`data_secrets.dat`) are encrypted with Windows DPAPI for the current user account and must be re-entered or re-authorized on another PC or account.** Also, **since `0.3.6`, CPU temperature was removed from the Basic hardware source and moved to the LHM source.**

## Highlights

- **Drag-and-drop registration & crisp icons**: Drop `.lnk`, `.exe`, `.cmd`, `.bat`, `.vbs`, folders, or `.url` files onto an empty slot to auto-resolve target path, arguments, and working directory and extract **256×256 icons** via `IShellLinkW` + `SHIL_JUMBO`. Web URLs fetch high-resolution favicons automatically, and dropping an image (`.png`, `.jpg`, `.webp`, `.ico`) onto a tile replaces its icon immediately.
- **Focus preservation (`WS_EX_NOACTIVATE`) & smart window switching**: Tapping a button does not steal focus from games, editors, or browsers. Supports running-indicator dots with `SW_RESTORE` (optional re-tap minimize), **Don't wait for window (run immediately)** for windowless CLI tools (skips the 8-second duplicate-launch wait), `IShellWindows` Explorer deduplication, and latest `app-*` version folder resolution.
- **Stream Deck controls & live widgets**: Includes a button vault and preset drawer, two-way Discord RPC (`discord-ipc-0` + OAuth2), speaker/mic mute and audio output switching, SMTC media controls and now playing title, hotkey recorder (`F13`–`F24`, `PrintScreen`, numpad) with delayed multi-actions, clock, hardware tiles (Basic / LHM / Manual), and stock/index/FX/crypto quote tiles.
- **Multi-page layouts, nested folders & custom styling**: Supports left/right swipe paging and multi-level tile folders. Configure `2×1`–`10×8` grids, `76px`–`180px` slots, solid/gradient/image backgrounds (blur & dim), 3 button styles (solid / translucent glass / transparent + shadow), and a 5-tab editor (**Action · Data · Shown items · Look · Manage**) with live preview.
- **Native CLI (`touchdeck-cli`) & live hot-reload**: Safely inspect, validate, and edit `config.json` from scripts or AI agents while the running GUI reloads changes with a 150 ms debounce.
- **Auto-update & multi-monitor stability**: Tracks the latest `ForUltraplayer/TouchDeck` release with `SHA256SUMS` verification and one-click replacement of the app and `touchdeck-cli.exe` (in installer/portable builds, or when already beside the executable), stays off the taskbar (`skipTaskbar`), clamps off-screen coordinates across monitor changes, guards against `Win+D`, and toggles Windows startup registration.

## Installation

Download a build from [GitHub Releases](https://github.com/ForUltraplayer/TouchDeck/releases/latest):

| File | Purpose |
|---|---|
| `TouchDeck-<version>-windows-x64-setup.exe` | **Installer (recommended)**. Installs both `touchdeck.exe` and `touchdeck-cli.exe` into `%LOCALAPPDATA%\TouchDeck` and creates Start menu and desktop shortcuts. |
| `TouchDeck-<version>-windows-x64-portable.zip` | Portable build. Includes `TouchDeck.exe`, `touchdeck-cli.exe`, and `portable.flag`; stores settings in `data/` inside the extracted folder. |
| `TouchDeck-<version>-windows-x64.exe` | Single executable. Downloaded by the in-app updater; if run directly, this file is the program itself, so do not delete it. |
| `TouchDeckCLI-<version>-windows-x64.exe` | Standalone CLI executable. Also downloaded and updated by the in-app updater for installer/portable builds (or when `touchdeck-cli.exe` already sits beside the app), and usable standalone without the installer or portable ZIP. |
| `SHA256SUMS` | SHA-256 hashes of the files above. The in-app updater replaces executables only after verifying against this file. |

Uninstall via Windows Settings > **Apps > Installed apps** (or Control Panel > Uninstall a program); startup registration is removed automatically. Button settings and icons remain in `%APPDATA%\TouchDeck` until deleted manually.

## Quick Start

### GUI workflow

1. Launch TouchDeck, enter edit mode, and drop shortcuts, executables, folders, or `.url` files onto empty slots.
2. Pull built-in volume, media, Discord, clock, hardware, or stock quote tiles from the preset drawer, then configure them across the **Action · Data · Shown items · Look · Manage** tabs.
3. To keep everything portable, create a `data/` folder next to the executable or click **"Switch to portable mode"** in Settings.

### CLI (`touchdeck-cli`)

- **Installer path**: `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe`
- **Portable path**: `<portable-dir>\touchdeck-cli.exe`
- **Command groups**: `config`, `page`, `tile` (supports nested `--folder`), `icon`, `backup`

See [`skills/touchdeck-cli/SKILL.md`](skills/touchdeck-cli/SKILL.md) for the full command reference, option tables, and runnable examples.

## Reference

<details>
<summary><strong>Stock, index, FX &amp; crypto quote tiles</strong></summary>

> **Bitcoin and Ethereum come from Upbit's official public API (no key), Nasdaq 100 futures and WTI from Yahoo Finance's public chart API, and every other quote from Naver Finance's unofficial API.** The Naver and Yahoo APIs are unofficial and may stop or change format without notice; the tile then shows `Quote format changed` or `Quote server error`.

- Drag the **Stock quote** tile from the preset drawer or switch an info tile to **Stock / index / FX / crypto quote**. Search with at least 2 characters (e.g. `Samsung`, `NVDA`, `AAPL`), or enter manually: 6-digit code for Korean stocks (e.g. `005930`) or exchange + ticker for US stocks (e.g. NASDAQ `AAPL`).
- Search only lists displayable symbols; some US symbols whose Naver code differs from the ticker (e.g. `BRK.B`, NYSE Arca ETFs with a `.K` suffix) are excluded.
- Built-in **Index / futures / FX / crypto** list: KOSPI, KOSDAQ, KOSPI 200 futures (nearest month), NASDAQ Composite, S&P 500, Dow Jones, USD/KRW, JPY/KRW (per 100 yen), Nasdaq 100 futures, WTI crude oil, Bitcoin, and Ethereum. Searching for other coins is not supported.
- Exchange rates are Hana Bank's posted rates. Indices/futures use points (`pt`), FX/crypto use won, and WTI uses dollars per barrel (`$/bbl`).
- Because Naver no longer serves CME Group quotes without login, Nasdaq 100 futures and WTI use Yahoo Finance continuous front-month quotes (`NQ=F`, `CL=F`) against Yahoo's previous settlement. They are marked `10 min delayed` and polled once per minute even during market hours.
- Crypto daily change is measured against Upbit's reference price at 00:00 UTC (09:00 KST).
- Refresh interval is 10 seconds during market hours and 30 minutes outside them (+10 min after close; market holidays are not detected):
  - Korean stocks 08:00–20:00 (includes Nextrade pre/after-market and ETFs), Korean indices 09:00–15:30, KOSPI 200 futures 08:45–15:45 (night session treated as closed), FX 09:00–02:00 next day (KST) — weekdays only
  - US stocks Sunday 21:00 to Friday 20:00 US Eastern (excluding daily 20:00–21:00: overnight 21:00–04:00, pre-market 04:00–09:30, regular 09:30–16:00, after-market 16:00–20:00); US indices regular session 09:30–16:00
  - Nasdaq 100 futures & WTI Sunday 17:00 to Friday 16:00 US Central (daily break 16:00–17:00)
  - Crypto is always treated as open and polled every 10 seconds (within Upbit's 10 req/s/IP limit; both coins in one request)
- On consecutive failures, backoff doubles from 15 seconds up to 10 minutes (30 minutes for unknown symbols); non-network failures for Nasdaq 100 futures and WTI wait at least 1 minute.
- Duplicate tiles share one request, only visible tiles on the current page are polled, and polling pauses while hidden in the tray.
- Tiles display name, price, change/rate (red up, blue down), and last fetch time; failures keep the last valid value and distinguish `Symbol not found`, `Network error`, `Quote server error`, and `Quote format changed`.
- Nextrade-traded Korean stocks show `Pre` (08:00–08:50, held until KRX opens) or `After` (15:30–20:00); otherwise KRX price. US stocks show `Overnight`, `Pre`, or `After` (indices/futures excluded). During a session switch with no trade yet, the previous extended-hours quote is retained until a newer regular trade or 12 hours (cleared on restart); unknown session names display `Ext.`.

</details>

<details>
<summary><strong>Hardware tile: LHM &amp; manual sources</strong></summary>

> **Since `0.3.6`, the basic hardware source no longer includes CPU temperature.** Existing tiles show `→LHM` for CPU temperature, and it cannot be newly selected under Basic.

- Select **Hardware** on the **Action** tab, then pick a source on the **Data** tab: **Basic (no install)**, **LHM** (all sensors including temperatures and fans), or **Manual (advanced)** (local URL value). Switching back to Basic with configured items clears them after confirmation.
- Up to 4 items per tile; on **Shown items**, customize label (up to 24 chars), unit, decimal digits, title color, and refresh interval (`2.5`, `5`, `10`, or `30s`). Reorder items by drag handle or up/down buttons.
- **Automatic value colors**: usage (`%`) turns yellow at 70% and red at 90%; temperatures (`°C`) turn yellow at 70°C and red at 85°C. When LHM exposes device limits (DDR5 `High Limit`/`Critical High Limit`, NVMe `Warning Temperature`/`Critical Temperature`), those limits take precedence. Voltage, power, clock, and fan speed stay neutral. Basic tiles pick title colors on the **Look** tab.
- **LHM** source (LibreHardwareMonitor 0.9.6+):
  1. Start LHM and enable Remote Web Server → Run (default `http://127.0.0.1:8085`).
  2. Quit via File → Exit and restart after changing settings (killing LHM discards changes).
  3. To block other PCs, open **Connection setup > Firewall > Block other PCs** and accept the Windows admin prompt.
  - **Warning**: LHM 0.9.6 cannot bind exclusively to `127.0.0.1` and listens on every network interface. **Block other PCs** adds an inbound TCP block rule (e.g. `TouchDeck - Block LHM web server (TCP 8085)`), taking priority over LHM's first-run allow rule; **Unblock** removes only that rule.
  - Because LHM 0.9.6 breaks web server auth on restart ([LHM issue #1552](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/issues/1552)), authentication is not recommended.
- **Manual (advanced)**: only `http://` URLs on `127.0.0.1`, `localhost`, or `[::1]` with a JSON Pointer (e.g. `/value`) are allowed. Sends GET only, ignores redirects and proxies, and fails after 0.5 s connect, 1 s total, or >1 MiB response. `localhost` tries IPv6 (`::1`) first—use `127.0.0.1` for IPv4-only servers.
- Shared URLs are deduplicated; failures retry at `5`, `10`, `20`, and `30s`, and polling stops 20 s after a tile leaves the screen. Error states distinguish `No response`, `Not found`, `Bad format`, key icon + `Login` (HTTP 401/403), and `Needs review`.
- LHM and manual tiles in imported configs start as `Needs review`. Because LHM's web server accepts fan control changes and min/max resets over GET, always inspect addresses in shared configs before allowing them (items picked via the sensor list generate read-only URLs).
- Web server credentials are stored separately in `data_secrets.dat`, encrypted with Windows DPAPI for the current user account, so they must be re-entered on another PC or account.

</details>

<details>
<summary><strong>Tile folders (sub-pages)</strong></summary>

| Item | Behavior |
|---|---|
| Create | In edit mode, tap an empty slot and choose **Tile folder** on the **Action** tab (distinct from **Open folder in Explorer**) |
| Open | Tap the folder tile; in edit mode, use **Save and open folder** in the editor or **Open tile folder** in the context menu |
| Go back | Footer **Back** button, breadcrumb path (`page › folder › …`), or swipe right inside the folder (pages do not turn inside a folder) |
| Move tiles | Copy/move list on the editor's **Manage** tab, or drag a tile onto the footer Back button or breadcrumb (via the vault works too) |
| What moves along | Copying, moving, vaulting, or deleting a folder moves every tile inside (non-empty deletion asks first) |
| Depth | Multi-level nesting allowed; at the deepest allowed level, creating/moving deeper is disabled with the reason shown |
| Slots | Same columns × rows as a page; no pagination inside a folder (split into subfolders when full) |
| Info tiles | Closed-folder tiles are not polled and start polling as soon as the folder opens |

- Deeply nested folders exceeding the limit in an imported config are moved to the vault along with their contents.
- Opening a config with tile folders in `0.3.5` or earlier fails to parse and resets to defaults (original preserved as `config.json.corrupt-<time>`). `0.3.6` shows them as unsupported without deleting contents. Export your config before downgrading.

</details>

<details>
<summary><strong>Native CLI (<code>touchdeck-cli</code>) &amp; live hot-reload</strong></summary>

- **Executable locations**:
  - NSIS installer: `%LOCALAPPDATA%\TouchDeck\touchdeck-cli.exe`
  - Portable ZIP: `<portable-dir>\touchdeck-cli.exe`
  - Standalone / source build: `TouchDeckCLI-<version>-windows-x64.exe` from Releases, or `cd src-tauri && cargo build --release --bin touchdeck-cli`
- **Commands**: `config path|show|validate|init|set`, `page list|add|rename|remove|move|set-active`, `tile list|get|add|update|remove|move|swap` (supports `--folder`), `icon set|clear`, `backup list|create|restore`
- **Safety**: global `--json` output with exit codes `0`–`5`, `--config <path>` isolation, `--dry-run` preview on mutations, atomic temp-file replacement, rotating backups in `backups/` (keeps latest 30), and DPAPI Discord secret preservation
- **Live hot-reload**: watches `config.json` with a 150 ms debounce, suppresses self-saves and identical payloads to avoid loops, and ignores invalid JSON without corrupting UI state
- **Agent guide**: [`skills/touchdeck-cli/SKILL.md`](skills/touchdeck-cli/SKILL.md)

</details>

<details>
<summary><strong>Tech stack &amp; folder structure</strong></summary>

| Area | Technology |
|---|---|
| Desktop runtime | [Tauri v2](https://v2.tauri.app/) (Windows WebView2) |
| Backend / Win32 | Rust (`windows` crate, `image`, `serde`) |
| Frontend | React 19, TypeScript, Vite, `lucide-react` |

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

</details>

## Building from Source

Requires Node.js 18+, Rust (`rustup`), Visual Studio Build Tools (Desktop development with C++), and Microsoft Edge WebView2 Runtime (built into Windows 10/11).

```powershell
# Development run
npm install
npm run tauri dev

# Build installer & single executable (add -- --no-bundle for exe only)
npm run tauri build
# Installer: src-tauri/target/release/bundle/nsis/
# Executable: src-tauri/target/release/touchdeck.exe

# Build standalone CLI binary
cd src-tauri
cargo build --release --bin touchdeck-cli
# Output: src-tauri/target/release/touchdeck-cli.exe
```

Create a `data/` directory beside the executable or click **"Switch to portable mode"** in Settings to store `config.json` and `assets/` locally.

## License

[MIT License](LICENSE)
