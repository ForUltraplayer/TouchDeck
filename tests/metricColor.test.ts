// @file metricColor.test.ts
// @brief Threshold mapping, LHM hardware-node temperature limit overrides, neutral unthresholded
//        values, title color preservation, and contrast readability on the dark tile background.

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  autoMetricKindOfRow,
  autoMetricKindOfSysStat,
  DEFAULT_THRESHOLDS,
  DEFAULT_TITLE_COLOR,
  metricLoadLevel,
  resolveRowValueColor,
  resolveSysStatValueColor,
  resolveThresholds,
  resolveTitleColor,
  roundForDisplay,
  STATE_COLORS,
} from "../src/metricColor.ts";
import type { DataRow, DataValueState } from "../src/dataTile.ts";

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

const ok = (value: number | boolean | string | null, limits?: [number, number] | null): DataValueState => ({
  status: "ok",
  value,
  message: null,
  ...(limits !== undefined ? { limits } : {}),
});

const row = (extra: Partial<DataRow>): DataRow => ({
  label: "CPU",
  url: "http://127.0.0.1:8085/Sensor?action=Get&id=/amdcpu/0/load/0",
  pointer: "/value",
  ...extra,
});

test("state colors are distinct and readable on the dark tile background", () => {
  for (const hex of [STATE_COLORS.normal, STATE_COLORS.load, STATE_COLORS.high, STATE_COLORS.neutral]) {
    assert.ok(contrast(hex, "#32353D") >= 4.4, `${hex} contrast on #32353D`);
  }
  assert.notEqual(STATE_COLORS.neutral, STATE_COLORS.normal);
  assert.equal(new Set([STATE_COLORS.normal, STATE_COLORS.load, STATE_COLORS.high, STATE_COLORS.neutral]).size, 4);
});

test("usage % default thresholds: <70 green, 70..<90 yellow, >=90 red", () => {
  assert.deepEqual(DEFAULT_THRESHOLDS.percent, { warn: 70, crit: 90 });
  assert.equal(metricLoadLevel(0, DEFAULT_THRESHOLDS.percent), "normal");
  assert.equal(metricLoadLevel(69.9, DEFAULT_THRESHOLDS.percent), "normal");
  assert.equal(metricLoadLevel(70, DEFAULT_THRESHOLDS.percent), "load");
  assert.equal(metricLoadLevel(89.99, DEFAULT_THRESHOLDS.percent), "load");
  assert.equal(metricLoadLevel(90, DEFAULT_THRESHOLDS.percent), "high");
  assert.equal(metricLoadLevel(100, DEFAULT_THRESHOLDS.percent), "high");
});

test("temperature °C default thresholds: <70 green, 70..<85 yellow, >=85 red", () => {
  assert.deepEqual(DEFAULT_THRESHOLDS.temperature, { warn: 70, crit: 85 });
  assert.equal(metricLoadLevel(35, DEFAULT_THRESHOLDS.temperature), "normal");
  assert.equal(metricLoadLevel(69.9, DEFAULT_THRESHOLDS.temperature), "normal");
  assert.equal(metricLoadLevel(70, DEFAULT_THRESHOLDS.temperature), "load");
  assert.equal(metricLoadLevel(84.9, DEFAULT_THRESHOLDS.temperature), "load");
  assert.equal(metricLoadLevel(85, DEFAULT_THRESHOLDS.temperature), "high");
  assert.equal(metricLoadLevel(105, DEFAULT_THRESHOLDS.temperature), "high");
});

test("LHM hardware-node High Limit and Critical High Limit override default °C thresholds", () => {
  const dimmRow = row({
    label: "DIMM",
    unit: "°C",
    color: "#38BDF8",
    preset: { source: "lhm", sensorId: "/memory/dimm/1/temperature/0" },
  });
  // DIMM limits: High Limit = 55 °C, Critical High Limit = 85 °C
  assert.equal(resolveRowValueColor(dimmRow, ok(54.9, [55, 85])), STATE_COLORS.normal);
  assert.equal(resolveRowValueColor(dimmRow, ok(55.0, [55, 85])), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(dimmRow, ok(84.9, [55, 85])), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(dimmRow, ok(85.0, [55, 85])), STATE_COLORS.high);

  // Invalid custom limits fall back to defaults (70 / 85)
  assert.deepEqual(resolveThresholds("temperature", [85, 55]), DEFAULT_THRESHOLDS.temperature);
  assert.deepEqual(resolveThresholds("temperature", [70, 70]), DEFAULT_THRESHOLDS.temperature);
  assert.deepEqual(resolveThresholds("temperature", [Number.NaN, 85]), DEFAULT_THRESHOLDS.temperature);
  // Custom limits do not apply to % metrics
  assert.deepEqual(resolveThresholds("percent", [55, 85]), DEFAULT_THRESHOLDS.percent);
});

test("data-tile rows classify by unit first, falling back to LHM SensorId when unit is absent", () => {
  assert.equal(autoMetricKindOfRow({ unit: "%" }), "percent");
  assert.equal(autoMetricKindOfRow({ unit: " % " }), "percent");
  assert.equal(autoMetricKindOfRow({ unit: "°C" }), "temperature");
  assert.equal(autoMetricKindOfRow({ unit: "℃" }), "temperature");
  assert.equal(autoMetricKindOfRow({ unit: "°F", preset: { source: "lhm", sensorId: "/amdcpu/0/temperature/2" } }), null);
  assert.equal(autoMetricKindOfRow({ preset: { source: "lhm", sensorId: "/amdcpu/0/temperature/2" } }), "temperature");
  assert.equal(autoMetricKindOfRow({ preset: { source: "lhm", sensorId: "/amdcpu/0/load/0" } }), "percent");
  for (const unit of ["MHz", "GHz", "W", "V", "RPM", "KB/s", "MB/s", "GB", ""]) {
    assert.equal(autoMetricKindOfRow({ unit }), null, `unit ${unit}`);
  }
});

test("stored color paints only the title and is ignored for values; unthresholded values stay neutral", () => {
  const pctRow = row({ unit: "%", color: "#F472B6" });
  const tempRow = row({ unit: "°C", color: "#38BDF8" });
  const powerRow = row({ unit: "W", color: "#4ADE80" });
  const clockRow = row({ unit: "MHz", color: "#F87171" });
  const freeRow = row({ label: "Custom", color: "#FACC15" });

  // Titles use stored color, or #94A3B8 when unset / invalid
  assert.equal(resolveTitleColor(pctRow.color), "#F472B6");
  assert.equal(resolveTitleColor(undefined), DEFAULT_TITLE_COLOR);
  assert.equal(resolveTitleColor(""), DEFAULT_TITLE_COLOR);
  assert.equal(resolveTitleColor("not-a-color"), DEFAULT_TITLE_COLOR);

  // Automatic rows use state color, ignoring stored row color
  assert.equal(resolveRowValueColor(pctRow, ok(40)), STATE_COLORS.normal);
  assert.equal(resolveRowValueColor(pctRow, ok(75)), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(pctRow, ok(95)), STATE_COLORS.high);
  assert.equal(resolveRowValueColor(tempRow, ok(60)), STATE_COLORS.normal);
  assert.equal(resolveRowValueColor(tempRow, ok(72)), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(tempRow, ok(88)), STATE_COLORS.high);

  // Unthresholded rows always use neutral default (never green, never stored color)
  assert.equal(resolveRowValueColor(powerRow, ok(120)), STATE_COLORS.neutral);
  assert.equal(resolveRowValueColor(clockRow, ok(5200)), STATE_COLORS.neutral);
  assert.equal(resolveRowValueColor(freeRow, ok("running")), STATE_COLORS.neutral);
  assert.equal(resolveRowValueColor(freeRow, ok(true)), STATE_COLORS.neutral);
  // Non-numeric value on a % row falls back to neutral
  assert.equal(resolveRowValueColor(pctRow, ok("N/A")), STATE_COLORS.neutral);

  // Unavailable / non-ok states stay grey
  assert.equal(resolveRowValueColor(pctRow, undefined), STATE_COLORS.unavailable);
  assert.equal(resolveRowValueColor(pctRow, { status: "unreachable", value: null, message: "timeout" }), STATE_COLORS.unavailable);
  assert.equal(resolveRowValueColor(powerRow, { status: "missing", value: null, message: null }), STATE_COLORS.unavailable);
});

test("built-in sys_stats metrics map % and °C to state colors and clocks to neutral", () => {
  for (const m of ["cpu_pct", "ram_pct", "gpu_pct", "vram_pct"]) {
    assert.equal(autoMetricKindOfSysStat(m), "percent", m);
    assert.equal(resolveSysStatValueColor(m, 50), STATE_COLORS.normal);
    assert.equal(resolveSysStatValueColor(m, 70), STATE_COLORS.load);
    assert.equal(resolveSysStatValueColor(m, 90), STATE_COLORS.high);
    assert.equal(resolveSysStatValueColor(m, null), STATE_COLORS.unavailable);
  }
  assert.equal(autoMetricKindOfSysStat("gpu_temp"), "temperature");
  assert.equal(resolveSysStatValueColor("gpu_temp", 69), STATE_COLORS.normal);
  assert.equal(resolveSysStatValueColor("gpu_temp", 70), STATE_COLORS.load);
  assert.equal(resolveSysStatValueColor("gpu_temp", 85), STATE_COLORS.high);

  for (const m of ["cpu_clk", "gpu_clk"]) {
    assert.equal(autoMetricKindOfSysStat(m), null, m);
    assert.equal(resolveSysStatValueColor(m, 5200), STATE_COLORS.neutral);
    assert.equal(resolveSysStatValueColor(m, undefined), STATE_COLORS.unavailable);
  }
  // Deprecated cpu_temp and unknown sys_stats keys have no automatic state
  for (const m of ["cpu_temp", "unknown_metric"]) {
    assert.equal(autoMetricKindOfSysStat(m), null, m);
    assert.equal(resolveSysStatValueColor(m, 50), STATE_COLORS.neutral);
    assert.equal(resolveSysStatValueColor(m, null), STATE_COLORS.unavailable);
  }
});

// C-10: state color matches the displayed value after rounding to `decimals`
test("threshold color matches the displayed value after rounding to decimals", () => {
  assert.equal(roundForDisplay(69.8, 0), 70);
  assert.equal(roundForDisplay(69.4, 0), 69);
  assert.equal(roundForDisplay(84.96, 1), 85);

  const pct0 = row({ unit: "%", decimals: 0 });
  assert.equal(resolveRowValueColor(pct0, ok(69.4)), STATE_COLORS.normal);
  assert.equal(resolveRowValueColor(pct0, ok(69.8)), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(pct0, ok(89.7)), STATE_COLORS.high);

  const temp1 = row({ unit: "°C", decimals: 1 });
  assert.equal(resolveRowValueColor(temp1, ok(84.94)), STATE_COLORS.load);
  assert.equal(resolveRowValueColor(temp1, ok(84.96)), STATE_COLORS.high);
  assert.equal(resolveRowValueColor(temp1, ok(54.96, [55, 85])), STATE_COLORS.load);

  // Omitted decimals rounds to 3 fraction digits, matching formatDataValue
  const pctAuto = row({ unit: "%" });
  assert.equal(resolveRowValueColor(pctAuto, ok(69.9999)), STATE_COLORS.load);
});

// Section 5 boundary inputs: lowercase °c, °F with limits present, NaN/Infinity, negative °C
test("handles lowercase °c, °F with limits, non-finite numbers and negative temperatures", () => {
  assert.equal(autoMetricKindOfRow({ unit: "°c" }), "temperature");
  assert.equal(resolveRowValueColor(row({ unit: "°c" }), ok(86)), STATE_COLORS.high);

  // °F ignores temperature limits and stays neutral
  const fahr = row({ unit: "°F", preset: { source: "lhm", sensorId: "/memory/dimm/1/temperature/0" } });
  assert.equal(autoMetricKindOfRow(fahr), null);
  assert.equal(resolveRowValueColor(fahr, ok(150, [55, 85])), STATE_COLORS.neutral);

  // Negative temperature is normal green; NaN/Infinity stay neutral on data rows and grey on sys_stats
  assert.equal(resolveRowValueColor(row({ unit: "°C" }), ok(-5)), STATE_COLORS.normal);
  assert.equal(resolveRowValueColor(row({ unit: "°C" }), ok(Number.NaN)), STATE_COLORS.neutral);
  assert.equal(resolveRowValueColor(row({ unit: "%" }), ok(Number.POSITIVE_INFINITY)), STATE_COLORS.neutral);
  assert.equal(resolveSysStatValueColor("cpu_pct", Number.NaN), STATE_COLORS.unavailable);
  assert.equal(resolveSysStatValueColor("gpu_temp", Number.POSITIVE_INFINITY), STATE_COLORS.unavailable);
});
