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
  - Explorer folders reuse an already open window for the same path through `IShellWindows` instead of opening a duplicate.
  - For apps that update into versioned folders (`app-*`), the newest version folder is found automatically.
- **Stream Deck basics & widget tiles**
  - **Button vault & preset drawer**: drag the built-in media, volume, Discord and widget buttons out of the drawer only when you need them, and park buttons you are not using in the vault.
  - **Two-way Discord RPC integration**: syncs and controls microphone mute and deafen state in real time through the local pipe (`discord-ipc-0`) and OAuth2 authorization.
  - **Volume / microphone mute**: speaker volume and mute (`%` / `MUTE` badge), microphone mute toggle (`MIC ON` / `MIC OFF`)
  - **Audio output switching**: cycle through or pick the active output device (speakers ↔ headset, etc.) with one tap
  - **Media control & now playing (SMTC)**: play/pause, next/previous track, stop, and the title of the track currently playing
  - **Hotkey recording & multi-actions**: a key-combination recorder and multi-step sequences with delays
  - **Info tiles**: live clock, a **configurable hardware monitor (CPU usage/clock/temperature, RAM, GPU usage/temperature/clock/VRAM)**, and a now-playing widget
  - **Multiple pages**: swipe left and right by touch or mouse, page buttons, copy or move buttons between pages
- **Design & layout customization**
  - Columns and rows (`2×1` to `10×8`), slot size (`76px` to `180px`), gap, corner radius, font size scaled to slot size, and rounded icon masking
  - Panel background: **solid color + opacity / gradient / custom background image (blur and dim controls)**
  - Three button styles (**solid / translucent glass / transparent + shadow**), corner badges and a top accent color
  - **Edit mode**: move and swap buttons by mouse or touch drag
- **Tray management, automatic updates & window stability**
  - **GitHub automatic updates**: checks the latest `ForUltraplayer/TouchDeck` release at startup; when a new version is found, Settings offers one-click download, replacement and restart.
  - Stays off the taskbar (`skipTaskbar`) and is managed from the system tray icon (show/hide/settings/quit).
  - Corrects off-screen positions when the multi-monitor layout changes, and offers a guard against `Win+D` (show desktop).
  - Put a `data/` folder (or `portable.flag`) next to the executable to run in portable mode: copy the folder to another PC and the same settings and icons come along. Discord integration data, however, is encrypted for the current Windows user (DPAPI), so Discord has to be authorized again on another PC or account.
  - Can register or unregister itself as a Windows startup program.

---

## Installation and removal

Download it from the [releases page](https://github.com/ForUltraplayer/TouchDeck/releases/latest).

| File | Purpose |
|---|---|
| `TouchDeck-<version>-windows-x64-setup.exe` | **Installer (recommended)**. Installs into your user folder and creates Start menu and desktop shortcuts. |
| `TouchDeck-<version>-windows-x64-portable.zip` | Portable build. Settings are stored in `data/` inside the extracted folder. |
| `TouchDeck-<version>-windows-x64.exe` | Single executable. This is the file the in-app updater downloads; if you run it directly, it is the program itself, so do not delete it. |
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
│   └── components/
│       ├── ButtonTile.tsx      # Tile rendering and touch/pointer drag
│       ├── ButtonEditorModal.tsx
│       └── SettingsDrawer.tsx
└── src-tauri/src/              # Rust Win32 native backend
    ├── config.rs               # Config load/save and portable path handling
    ├── win_shell.rs            # .lnk/.url resolution and 256px Jumbo icon extraction
    ├── win_focus.rs            # Window restore and foreground activation, Explorer de-duplication
    ├── win_media.rs            # Core Audio volume control, media keys, hotkeys
    ├── win_window.rs           # Startup shortcut management
    └── lib.rs                  # Tauri commands and system tray
```
