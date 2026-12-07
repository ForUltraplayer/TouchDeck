/**
 * @file actionCompat.ts
 * @brief Tiles written by a newer version: an action with a type or widget kind this version does
 *        not know is wrapped as { type: "unsupported", raw } when a config arrives from the
 *        backend and unwrapped unchanged before one goes back, so it survives a save untouched.
 *        Data tile rows are normalized on the way in.
 */
// .ts extension: the node test runner loads this file without a bundler
import { normalizeDataRows } from "./dataTile.ts";
import type { ButtonAction, ButtonItem, DeckConfig } from "./types";

// Same lists and rule as KNOWN_ACTION_TYPES / KNOWN_WIDGET_KINDS in src-tauri/src/config.rs
const KNOWN_ACTION_TYPES = [
  "app", "folder", "url", "media", "volume", "audio_device", "hotkey", "page", "multi", "discord", "widget",
];
const KNOWN_WIDGET_KINDS = ["clock", "sys_stats", "now_playing", "stock", "data"];

type Json = Record<string, unknown>;
const isJson = (v: unknown): v is Json => typeof v === "object" && v !== null && !Array.isArray(v);

// A type outside the list, a widget kind outside the list, or a multi tile with such a step
export const isUnknownAction = (raw: Json): boolean => {
  const text = (key: string) => (typeof raw[key] === "string" ? (raw[key] as string) : null);
  const type = text("type");
  if (type === "widget") {
    const kind = text("kind");
    return kind !== null && !KNOWN_WIDGET_KINDS.includes(kind);
  }
  if (type === "multi") {
    return (
      Array.isArray(raw.steps) &&
      raw.steps.some((s) => isJson(s) && isJson(s.action) && isUnknownAction(s.action))
    );
  }
  return type !== null && !KNOWN_ACTION_TYPES.includes(type);
};

const wrapAction = (action: ButtonAction): ButtonAction => {
  const raw = action as unknown as Json;
  // Already wrapped: wrapping twice must not nest it
  if (action.type === "unsupported" && isJson(raw.raw)) return action;
  if (isUnknownAction(raw)) return { type: "unsupported", raw };
  // Rows are the one data tile field the tile, the editor and the poller walk into
  return action.type === "widget" && action.kind === "data" ? { ...action, rows: normalizeDataRows(raw.rows) } : action;
};

const unwrapAction = (action: ButtonAction): ButtonAction =>
  action.type === "unsupported" ? (action.raw as unknown as ButtonAction) : action;

// Every tile of the config: page slots and the vault. Steps of a known multi tile are all known,
// since one unknown step makes the whole multi tile unsupported.
const mapActions = (config: DeckConfig, f: (a: ButtonAction) => ButtonAction): DeckConfig => {
  const item = (b: ButtonItem): ButtonItem => ({ ...b, action: f(b.action) });
  return {
    ...config,
    pages: config.pages.map((p) => ({
      ...p,
      slots: Object.fromEntries(Object.entries(p.slots).map(([k, b]) => [k, item(b)])),
    })),
    ...(config.vault ? { vault: config.vault.map(item) } : {}),
  };
};

// Config from the backend (load, import)
export const wrapConfig = (config: DeckConfig) => mapActions(config, wrapAction);
// Config to the backend (save, export)
export const unwrapConfig = (config: DeckConfig) => mapActions(config, unwrapAction);
