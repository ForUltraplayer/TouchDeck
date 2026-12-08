/**
 * @file metricColor.ts
 * @brief Hardware tile state colors and thresholds in one place: usage (%) and temperature (°C)
 *        values are colored automatically (normal green, load yellow, high load red), metrics
 *        without thresholds use a neutral default value color, and stored row/tile colors paint
 *        only the metric title (defaulting to grey when unset).
 */
// .ts extensions: the node test runner loads this file directly without a bundler
import { parseHexColor } from "./color.ts";
import type { DataRow, DataValueState } from "./dataTile.ts";

// Fixed palette readable on the dark tile background (#32353D); neutral is intentionally not green
// so unthresholded metrics (clock, power, fan, voltage, network) never look like a judged "normal".
export const STATE_COLORS = {
  normal: "#4ADE80",
  load: "#FACC15",
  high: "#F87171",
  neutral: "#F1F5F9",
  unavailable: "#94A3B8",
} as const;

export const DEFAULT_TITLE_COLOR = "#94A3B8";

export interface MetricThresholds {
  warn: number;
  crit: number;
}

export const DEFAULT_THRESHOLDS = {
  percent: { warn: 70, crit: 90 },
  temperature: { warn: 70, crit: 85 },
} as const satisfies Record<"percent" | "temperature", MetricThresholds>;

export type AutoMetricKind = keyof typeof DEFAULT_THRESHOLDS;
export type MetricLoadLevel = "normal" | "load" | "high";

const SYS_STAT_AUTO_KIND: Record<string, AutoMetricKind> = {
  cpu_pct: "percent",
  ram_pct: "percent",
  gpu_pct: "percent",
  vram_pct: "percent",
  gpu_temp: "temperature",
};

export function autoMetricKindOfSysStat(metric: string): AutoMetricKind | null {
  return SYS_STAT_AUTO_KIND[metric] ?? null;
}

// Unit takes precedence (a user who changed a row's unit to °F or RPM gets no °C threshold); when
// unit is omitted on an LHM preset row, fall back to its SensorId category.
export function autoMetricKindOfRow(row: Pick<DataRow, "unit" | "preset">): AutoMetricKind | null {
  const unit = row.unit?.trim() ?? "";
  if (unit !== "") {
    if (unit === "%") return "percent";
    if (unit === "°C" || unit === "°c" || unit === "℃") return "temperature";
    return null;
  }
  if (row.preset?.source === "lhm") {
    const id = row.preset.sensorId.toLowerCase();
    if (id.includes("/load/")) return "percent";
    if (id.includes("/temperature/")) return "temperature";
  }
  return null;
}

export function resolveThresholds(
  kind: AutoMetricKind,
  customLimits?: readonly [number, number] | null,
): MetricThresholds {
  if (
    kind === "temperature" &&
    customLimits &&
    customLimits.length === 2 &&
    Number.isFinite(customLimits[0]) &&
    Number.isFinite(customLimits[1]) &&
    customLimits[0] < customLimits[1]
  ) {
    return { warn: customLimits[0], crit: customLimits[1] };
  }
  return DEFAULT_THRESHOLDS[kind];
}

// Round to the same precision shown on screen (formatDataValue uses 3 fraction digits when
// decimals is omitted) so state color always matches the displayed number at boundaries.
export function roundForDisplay(value: number, decimals?: number): number {
  const digits = decimals === undefined ? 3 : Math.min(20, Math.max(0, Math.trunc(decimals)));
  const rounded = Number(value.toFixed(digits));
  return Number.isFinite(rounded) ? rounded : value;
}

export function metricLoadLevel(value: number, thresholds: MetricThresholds): MetricLoadLevel {
  if (value >= thresholds.crit) return "high";
  if (value >= thresholds.warn) return "load";
  return "normal";
}

// Stored color paints only the metric title (.widget-k); unset stays #94A3B8 as in v0.4.0.
export function resolveTitleColor(storedColor: string | null | undefined): string {
  return parseHexColor(storedColor ?? "") ?? DEFAULT_TITLE_COLOR;
}

// Data tile value color: automatic state for % and °C (with LHM hardware-node limits when present),
// judged on the display-rounded number so boundary colors match the shown text; neutral default
// for all other metrics, grey when unavailable. Never uses the stored row color.
export function resolveRowValueColor(
  row: Pick<DataRow, "unit" | "preset" | "decimals">,
  state: DataValueState | undefined,
): string {
  if (!state || state.status !== "ok" || state.value === null) {
    return STATE_COLORS.unavailable;
  }
  const autoKind = autoMetricKindOfRow(row);
  if (autoKind && typeof state.value === "number" && Number.isFinite(state.value)) {
    const displayed = roundForDisplay(state.value, row.decimals);
    return STATE_COLORS[metricLoadLevel(displayed, resolveThresholds(autoKind, state.limits))];
  }
  return STATE_COLORS.neutral;
}

// Built-in sys_stats value color: automatic state for % and °C, neutral for clocks, grey when missing.
export function resolveSysStatValueColor(metric: string, value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return STATE_COLORS.unavailable;
  }
  const autoKind = autoMetricKindOfSysStat(metric);
  if (!autoKind) return STATE_COLORS.neutral;
  return STATE_COLORS[metricLoadLevel(value, DEFAULT_THRESHOLDS[autoKind])];
}
