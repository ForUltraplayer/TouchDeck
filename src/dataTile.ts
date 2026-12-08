/**
 * @file dataTile.ts
 * @brief Data tile model shared by the tile, the editor and the poller: rows, backend value
 *        states, built-in source definitions, and pure helpers (URL check, value text, poll targets,
 *        the sensor picker's device groups and filters).
 */
import type { ButtonAction } from "./types";

export interface DataRow {
  label: string;
  url: string;
  pointer: string;
  unit?: string;
  // Fraction digits of a number; absent keeps the value as received
  decimals?: number;
  // Metric title color on the tile; absent stays grey (#94A3B8). Values never use this color.
  color?: string;
  // Built-in source and item the row was picked from. The tile always uses url and pointer.
  preset?: { source: string; sensorId: string };
}

// "auth": HTTP 401 or 403, on a tile and in the editor alike.
export type DataStatus = "ok" | "pending" | "unreachable" | "missing" | "format" | "invalid" | "auth";

export interface DataValueState {
  status: DataStatus;
  value: number | boolean | string | null;
  message: string | null;
  // Hardware-node temperature [warn, crit] thresholds when LHM reports High Limit / Critical High Limit
  limits?: [number, number] | null;
}

export interface DataSourceDef {
  id: string;
  name: string;
  // Card name; null uses name
  shortName: string | null;
  version: number;
  requires: string;
  homepage: string;
  download: string;
  // UI text keys
  setup: string[];
  warnings: string[];
  baseUrl: string;
  auth: string | null;
  health: string | null;
  list: { url: string } | null;
  value: { url: string; pointer: string };
  // Sensor picker device tabs; may be empty
  devices: DeviceRule[];
}

export interface DeviceRule {
  key: string;
  // Group id prefixes: "/nic" matches "/nic" and "/nic/..."
  groups: string[];
}

export interface SourceItem {
  id: string;
  label: string;
  kind: string | null;
  groupId: string;
  group: string;
  display: string | null;
  unit: string | null;
  decimals: number | null;
  url: string;
  pointer: string;
  limits?: [number, number] | null;
}

export interface SourceProbe {
  status: DataStatus;
  message: string | null;
  items: SourceItem[];
}

export interface DataCredentialInfo {
  port: number;
  username: string;
}

// Inbound block rule for a source's web server port (Rust win_firewall::FirewallStatus)
export interface FirewallStatus {
  port: number;
  ruleName: string;
  ruleExists: boolean;
  blocked: boolean;
  firewallOn: boolean;
}

export interface DataTarget {
  url: string;
  pointer: string;
  intervalMs: number;
  source?: string;
}

// Sources of a hardware tile besides the built-in data sources: "basic" is the sys_stats tile
// (no install), "manual" a data tile with typed URLs.
export const BASIC_SOURCE = "basic";
export const MANUAL_SOURCE = "manual";
// Items of a sys_stats tile that has none chosen
export const DEFAULT_METRICS = ["cpu_pct", "ram_pct"];

export const DATA_INTERVALS = [2500, 5000, 10000, 30000];
export const DEFAULT_DATA_INTERVAL = 2500;
export const MAX_DATA_ROWS = 4;
const LOOPBACK_HOSTS = ["127.0.0.1", "localhost", "[::1]"];

// The one place the editor takes a tile URL apart; the backend applies the same rule (data.rs
// LocalUrl::parse) before every request. `origin` is the "http://authority" prefix of any http URL,
// as typed, so an imported row that points elsewhere still shows its own address. `port` is set
// only for a URL the tiles could request: printable ASCII without backslash or fragment, one of
// the three loopback hosts, an optional port 1-65535, then the end, a path or a query. "@" is
// refused only before the host (userinfo), which the host check does: in the path or query it is
// allowed, as in the backend.
function parseDataUrl(text: string): { origin: string; port: number | null } | null {
  const m = /^http:\/\/([^/?]*)/i.exec(text);
  if (!m) return null;
  const hostPort = /^(\[[^\]]*\]|[^:]*)(?::(\d{1,5}))?$/.exec(m[1]);
  const port = hostPort?.[2] === undefined ? 80 : Number(hostPort[2]);
  const requestable =
    /^[\x21-\x7e]*$/.test(text) &&
    !/[\\#]/.test(text) &&
    hostPort !== null &&
    LOOPBACK_HOSTS.includes(hostPort[1].toLowerCase()) &&
    port >= 1 &&
    port <= 65535;
  return { origin: m[0], port: requestable ? port : null };
}

// The editor's early warning only
export const isLoopbackUrl = (text: string) => parseDataUrl(text)?.port != null;

// Port a login is stored under; null for anything the tiles could not request (a half-typed
// port, port 0 or over 65535, another host).
export const portOf = (url: string) => parseDataUrl(url)?.port ?? null;

// "http://host:port" as typed, also for a URL the tiles could not request; "" for anything else
export const originOf = (url: string) => parseDataUrl(url)?.origin ?? "";

export const isPointer = (pointer: string) => pointer === "" || pointer.startsWith("/");

export const dataKey = (url: string, pointer: string) => `${url}\n${pointer}`;

export type DataWidget = Extract<ButtonAction, { type: "widget" }>;

export const isDataWidget = (action: ButtonAction): action is DataWidget =>
  action.type === "widget" && action.kind === "data";

// What a data tile shows instead of its rows. No rows comes first: a tile an older version saved
// without its rows and review flag has nothing to review, and shows as not set up.
export const dataTileNotice = (action: DataWidget): "noRows" | "review" | null =>
  (action.rows ?? []).length === 0 ? "noRows" : action.confirmed !== true ? "review" : null;

// Rows of the confirmed data tiles among `actions`, one target per URL and pointer. Tiles not
// confirmed (imported) are never asked for.
export function collectDataTargets(actions: ButtonAction[]): DataTarget[] {
  const seen = new Map<string, DataTarget>();
  actions
    .filter(isDataWidget)
    .filter((a) => a.confirmed === true)
    .forEach((a) =>
      (a.rows ?? []).slice(0, MAX_DATA_ROWS).forEach((row) => {
        const key = dataKey(row.url, row.pointer);
        const intervalMs = a.intervalMs ?? DEFAULT_DATA_INTERVAL;
        const prev = seen.get(key);
        seen.set(key, {
          url: row.url,
          pointer: row.pointer,
          intervalMs: Math.min(prev?.intervalMs ?? intervalMs, intervalMs),
          source: prev?.source ?? row.preset?.source,
        });
      })
    );
  return Array.from(seen.values());
}

export function formatDataValue(state: DataValueState | undefined, row: DataRow, locale: string): string {
  if (!state || state.status !== "ok" || state.value === null) return "--";
  const { value } = state;
  if (typeof value === "boolean") return value ? "ON" : "OFF";
  if (typeof value === "string") return value;
  const text =
    row.decimals === undefined
      ? value.toLocaleString(locale, { maximumFractionDigits: 3 })
      : value.toLocaleString(locale, {
          minimumFractionDigits: row.decimals,
          maximumFractionDigits: row.decimals,
        });
  return row.unit ? `${text}${row.unit.startsWith("%") || row.unit.startsWith("°") ? "" : " "}${row.unit}` : text;
}

// Short row label from a sensor name: "Core (Tctl/Tdie)" -> "Core", "GPU Hot Spot" -> "GPU Hot Spot"
export function defaultRowLabel(item: SourceItem): string {
  const base = item.label.replace(/\s*\(.*\)\s*/g, " ").trim() || item.label;
  return base.length <= 16 ? base : base.slice(0, 16).trim();
}

export function rowFromItem(item: SourceItem, source: string): DataRow {
  return {
    label: defaultRowLabel(item),
    url: item.url,
    pointer: item.pointer,
    ...(item.unit ? { unit: item.unit } : {}),
    ...(item.decimals !== null ? { decimals: item.decimals } : {}),
    preset: { source, sensorId: item.id },
  };
}

export const OTHER_DEVICE = "other";

export const deviceOf = (groupId: string, devices: DeviceRule[]) =>
  devices.find((d) => d.groups.some((p) => groupId === p || groupId.startsWith(`${p}/`)))?.key ?? OTHER_DEVICE;

// No value, "-", or a number that reads 0 ("0.0 KB/s", "0,0 %"). Text that is not a number counts
// as a value.
export function isIdleDisplay(display: string | null): boolean {
  const text = display?.trim() ?? "";
  return text === "" || text === "-" || Number.parseFloat(text.replace(",", ".")) === 0;
}

export interface SensorGroup {
  id: string;
  name: string;
  device: string;
  items: SourceItem[];
  // Every value idle: an unplugged adapter or an empty slot
  idle: boolean;
}

export function groupItems(items: SourceItem[], devices: DeviceRule[]): SensorGroup[] {
  const map = new Map<string, SensorGroup>();
  items.forEach((i) => {
    const group = map.get(i.groupId) ?? { id: i.groupId, name: i.group, device: deviceOf(i.groupId, devices), items: [], idle: true };
    group.items.push(i);
    group.idle = group.idle && isIdleDisplay(i.display);
    map.set(i.groupId, group);
  });
  return Array.from(map.values());
}

export interface SensorFilter {
  query: string;
  // null shows every device or type
  device: string | null;
  type: string | null;
  showAll: boolean;
}

// Groups left after the filters, and how many idle groups of the chosen device "show all" governs
// (counted whether it is on or off). A group holding a picked item always shows, so a pick can be
// taken back.
export function filterGroups(groups: SensorGroup[], f: SensorFilter, isPicked: (item: SourceItem) => boolean) {
  const q = f.query.trim().toLowerCase();
  const ofDevice = groups.filter((g) => f.device === null || g.device === f.device);
  const idle = ofDevice.filter((g) => g.idle && !g.items.some(isPicked));
  const kept = f.showAll ? ofDevice : ofDevice.filter((g) => !idle.includes(g));
  const shown = kept
    .map((g) => ({
      ...g,
      items: g.items.filter(
        (i) =>
          (f.type === null || i.kind === f.type) &&
          (!q || `${g.name} ${i.label} ${i.kind ?? ""}`.toLowerCase().includes(q))
      ),
    }))
    .filter((g) => g.items.length > 0);
  return { shown, idle: idle.length };
}

// Picked items under each device tab, counted over the whole list whatever the filters show.
// A row not in the list (typed by hand, or a sensor the program no longer reports) counts nowhere.
export const pickedPerDevice = (groups: SensorGroup[], isPicked: (item: SourceItem) => boolean) =>
  groups.reduce<Record<string, number>>((acc, g) => {
    const n = g.items.filter(isPicked).length;
    return n > 0 ? { ...acc, [g.device]: (acc[g.device] ?? 0) + n } : acc;
  }, {});

// The list with the entry at `from` moved to `to`; an index out of range leaves it as it was
export function moveItem<T>(list: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return list;
  const next = list.filter((_, i) => i !== from);
  next.splice(to, 0, list[from]);
  return next;
}

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

// Rows as they arrive in a config. The backend keeps whatever a file holds, so a damaged or
// hand-edited file must not break the editor or the poller: anything but an object with a string
// url is dropped, and a known field of the wrong type is dropped from its row. Other fields stay.
export function normalizeDataRows(raw: unknown): DataRow[] {
  if (!Array.isArray(raw)) return [];
  return (raw as unknown[]).filter(isRecord).flatMap((row) => {
    const { label, url, pointer, unit, decimals, color, preset, ...rest } = row;
    if (typeof url !== "string") return [];
    return [
      {
        ...rest,
        label: typeof label === "string" ? label : "",
        url,
        pointer: typeof pointer === "string" ? pointer : "",
        ...(typeof unit === "string" ? { unit } : {}),
        // toLocaleString throws outside 0-20 fraction digits
        ...(typeof decimals === "number" && Number.isInteger(decimals) && decimals >= 0 && decimals <= 20
          ? { decimals }
          : {}),
        ...(typeof color === "string" ? { color } : {}),
        ...(isRecord(preset) && typeof preset.source === "string" && typeof preset.sensorId === "string"
          ? { preset: { source: preset.source, sensorId: preset.sensorId } }
          : {}),
      },
    ];
  });
}

// Source a data tile was set up with: the source of its picked rows, manual for typed rows only,
// `fallback` (the first built-in source) for a tile without rows.
export const dataSourceOf = (rows: DataRow[], fallback: string) =>
  rows.find((r) => r.preset)?.preset?.source ?? (rows.length > 0 ? MANUAL_SOURCE : fallback);

// Rows the tile drops when its source changes to `next`: only the basic source has no rows.
export const rowsLostBySwitch = (action: DataWidget, next: string) =>
  next === BASIC_SOURCE && action.kind === "data" ? (action.rows ?? []).length : 0;

// The tile after its hardware source changes. Both kinds keep the metrics, so the basic items come
// back after a round trip; rows never carry into a sys_stats tile (an imported tile's rows would
// otherwise skip the review on the way back).
export function switchHardwareSource(action: DataWidget, next: string): DataWidget {
  const metrics = action.metrics && action.metrics.length > 0 ? action.metrics : DEFAULT_METRICS;
  if (next === BASIC_SOURCE) return { type: "widget", kind: "sys_stats", metrics };
  if (action.kind === "data") return action;
  // A tile set up here is the user's own, so it may request right away.
  return { type: "widget", kind: "data", metrics, rows: [], intervalMs: DEFAULT_DATA_INTERVAL, confirmed: true };
}

// Rows the editor reads a current number for (shown in the digits chips): valid addresses not
// asked yet, each once, whatever their order. On a tile under review only rows added since the
// editor opened are read (`held`: the keys it had then); null reads every row.
export const rowsToRead = (rows: DataRow[], asked: ReadonlySet<string>, held: ReadonlySet<string> | null): DataRow[] => {
  const keys = rows.map((r) => dataKey(r.url, r.pointer));
  return rows.filter(
    (r, i) =>
      isLoopbackUrl(r.url) && isPointer(r.pointer) && keys.indexOf(keys[i]) === i && !asked.has(keys[i]) && !held?.has(keys[i])
  );
};
