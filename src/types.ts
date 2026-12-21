import type { DataRow } from "./dataTile";

export interface WindowConfig {
  x: number | null;
  y: number | null;
  alwaysOnTop: boolean;
  desktopLayer: boolean;
  locked: boolean;
}

export interface GridConfig {
  columns: number;
  rows: number;
  cellSize: number;
  gap: number;
  borderRadius: number;
}

export interface ThemeConfig {
  backgroundType: "solid" | "gradient" | "image";
  backgroundColor: string;
  backgroundOpacity: number;
  gradientEndColor: string;
  backgroundImage: string | null;
  backgroundBlur: number;
  backgroundDim: number;
  fontFamily: string;
  defaultButtonColor: string;
  defaultButtonOpacity: number;
  buttonStyle?: "solid" | "glass" | "transparent";
  autoFontSize?: boolean;
  iconRounded?: boolean;
}

export interface MultiStep {
  action: ButtonAction;
  delayMs: number;
}

export type ButtonAction =
  | {
      type: "app";
      exe: string;
      args?: string;
      workDir?: string;
      procName?: string;
      classHint?: string;
      titleHint?: string;
      toggleMinimize?: boolean;
      noWindowWait?: boolean;
    }
  | {
      type: "folder";
      path: string;
    }
  | {
      type: "url";
      url: string;
    }
  | {
      type: "media";
      command: "play_pause" | "next" | "prev" | "stop";
    }
  | {
      type: "volume";
      command: "up" | "down" | "mute";
      step: number;
      target?: "speaker" | "mic";
    }
  | {
      type: "audio_device";
      deviceId?: string | null;
    }
  | {
      type: "hotkey";
      keys: string[];
    }
  | {
      type: "page";
      pageIndex: number;
    }
  | {
      type: "multi";
      steps: MultiStep[];
    }
  | {
      type: "discord";
      command: "mute" | "deaf" | "disconnect";
    }
  | {
      type: "widget";
      kind: "clock" | "sys_stats" | "now_playing" | "stock" | "data";
      metrics?: string[];
      // Stock tiles only
      market?: StockMarket;
      symbol?: string;
      // Data tiles only. confirmed false or absent (an imported tile): never requested.
      rows?: DataRow[];
      intervalMs?: number;
      confirmed?: boolean;
    }
  // A tile folder: a grid of its own tiles opened in place on the deck (deckFolder.ts), not to be
  // confused with "folder", which opens a folder in Explorer. Fields from newer versions are kept
  // at run time: every change copies the action with a spread.
  | {
      type: "deck_folder";
      slots: Record<string, ButtonItem>;
    }
  // A type or widget kind from a newer version, kept as read and never run (actionCompat.ts)
  | {
      type: "unsupported";
      raw: Record<string, unknown>;
    };

// kidx: Korean index, kfut: KOSPI 200 futures, uidx: US index, fx: won exchange rate,
// ufut: US index futures, energy: oil futures, crypto: Upbit KRW market
export type StockMarket =
  | "krx"
  | "nas"
  | "nys"
  | "ams"
  | "kidx"
  | "kfut"
  | "uidx"
  | "fx"
  | "ufut"
  | "energy"
  | "crypto";

export interface StockQuote {
  name: string;
  price: number;
  // Signed change against the previous close
  change: number;
  changePct: number;
  decimals: number;
  currency: string;
  // Minutes the source delays the quote by; 0 when realtime
  delayMinutes: number;
  // Price from outside the regular session: NXT pre- or after-market of a Korean stock, or the
  // overnight, pre- or after-market of a US stock, or "extended" for a session value the backend
  // does not know; null for the regular price
  session: "overnight" | "pre" | "after" | "extended" | null;
  // Unix milliseconds of the last successful fetch
  fetchedAt: number;
}

// "format": the unofficial quote API answered with a shape the app no longer understands
export type StockErrorKind = "not_found" | "network" | "api" | "format";

export interface StockSearchHit {
  market: StockMarket;
  symbol: string;
  name: string;
}

// The last good quote survives later failures; error describes the latest attempt
export interface StockTileState {
  quote: StockQuote | null;
  error: { kind: StockErrorKind; message: string | null } | null;
}

// The backend never sends the client secret or the tokens, only whether a secret is stored.
export interface DiscordConfig {
  clientId: string;
  clientSecretSet?: boolean;
}

export interface DiscordState {
  pipeConnected: boolean;
  authenticated: boolean;
  muted: boolean;
  deaf: boolean;
  inVoice: boolean;
  lastError: string | null;
}

export interface ButtonItem {
  id: string;
  label: string;
  showLabel: boolean;
  fontSize: number;
  textColor: string;
  bgColor: string | null;
  bgOpacity: number | null;
  iconPath: string | null;
  badge?: string | null;
  accentColor?: string | null;
  action: ButtonAction;
}

export interface DeckPage {
  id: string;
  name: string;
  slots: Record<string, ButtonItem>;
}

export interface DeckConfig {
  version: number;
  window: WindowConfig;
  grid: GridConfig;
  theme: ThemeConfig;
  pages: DeckPage[];
  vault?: ButtonItem[];
  discord?: DiscordConfig;
  autoCheckUpdate?: boolean;
  // null or absent follows the Windows display language
  language?: Language | null;
  // Managed by the backend autostart command to survive installer upgrades
  autostart?: boolean | null;
  // Optional active page index used for startup and external hot-reload page switching
  activePage?: number | null;
}

export type Language = "ko" | "en" | "ja";

export interface UpdateInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  downloadUrl: string | null;
  notes: string;
}

export interface EnvInfo {
  dataDir: string;
  isPortable: boolean;
  autostart: boolean;
}

export interface VolumeState {
  level: number;
  muted: boolean;
  micMuted: boolean;
}

export interface AudioDeviceInfo {
  id: string;
  name: string;
  isDefault: boolean;
}

export interface NowPlayingInfo {
  title: string;
  artist: string;
  playing: boolean;
}

export interface SystemStats {
  cpuPercent: number;
  memPercent: number;
  cpuClockMhz: number | null;
  gpuPercent: number | null;
  gpuTempC: number | null;
  gpuClockMhz: number | null;
  vramPercent: number | null;
  gpuName: string | null;
}

export interface RunningStatus {
  running: string[];
  foregroundProc: string;
}

export interface ResolvedDrop {
  kind: "app" | "folder" | "url" | "image";
  label: string;
  exe: string;
  args: string;
  workDir: string;
  procName: string;
  url: string;
  iconPath: string | null;
}
