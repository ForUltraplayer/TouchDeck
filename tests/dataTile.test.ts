// @file dataTile.test.ts
// @brief Data tile helpers: the editor's loopback URL check matches the backend rule, poll targets
//        skip unconfirmed (imported) tiles and merge shared URLs, values format with unit and
//        decimals, and a picked sensor becomes a row with its source reference.

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  BASIC_SOURCE,
  collectDataTargets,
  dataSourceOf,
  dataTileNotice,
  normalizeDataRows,
  MANUAL_SOURCE,
  rowsLostBySwitch,
  rowsToRead,
  switchHardwareSource,
  dataKey,
  defaultRowLabel,
  formatDataValue,
  isLoopbackUrl,
  isPointer,
  moveItem,
  originOf,
  portOf,
  rowFromItem,
  type DataRow,
  type SourceItem,
} from "../src/dataTile.ts";
import type { ButtonAction } from "../src/types.ts";

test("only plain http to the three loopback hosts passes", () => {
  for (const ok of [
    "http://127.0.0.1:8085/data.json",
    "HTTP://LocalHost:8085",
    "http://[::1]:9000/a?b=c",
    "http://127.0.0.1?x=1",
    "http://127.0.0.1:8085/Sensor?action=Get&id=/nic/%257B0%257D/load/1",
  ]) {
    assert.equal(isLoopbackUrl(ok), true, ok);
  }
  for (const bad of [
    "https://127.0.0.1:8085/",
    "http://192.168.0.2:8085/",
    "http://localhost.example.com/",
    "http://127.0.0.1@evil.example/",
    "http://127.0.0.1:8085@evil.example/",
    "http://[::2]/",
    "http://127.0.0.1:/",
    "http://127.0.0.1:0/",
    "http://127.0.0.1:65536/",
    "http://127.0.0.1:8085/a b",
    "http://127.0.0.1:8085/a\\b",
    "http://127.0.0.1:8085/#x",
    "http://127.0.0.1:8085/온도",
    "",
  ]) {
    assert.equal(isLoopbackUrl(bad), false, bad);
  }
  assert.equal(isPointer(""), true);
  assert.equal(isPointer("/value"), true);
  assert.equal(isPointer("value"), false);
  assert.equal(portOf("http://127.0.0.1:8085/data.json"), 8085);
  assert.equal(portOf("http://[::1]/"), 80);
});

test("@ is refused only before the host, and portOf names only ports the tiles can request", () => {
  // The same inputs as data.rs LocalUrl::parse in at_is_allowed_in_path_and_query_only.
  assert.equal(isLoopbackUrl("http://127.0.0.1:8085/a@b?c=d@e"), true);
  assert.equal(isLoopbackUrl("http://user@127.0.0.1:8085/"), false);
  assert.equal(isLoopbackUrl("http://user:pw@127.0.0.1:8085/"), false);
  assert.equal(portOf("http://127.0.0.1:8085/a@b"), 8085);
  for (const bad of ["http://127.0.0.1:", "http://127.0.0.1:80a/", "http://127.0.0.1:0/", "http://127.0.0.1:65536/", "http://192.168.0.2:8085/", "http://user@127.0.0.1:8085/"]) {
    assert.equal(portOf(bad), null, bad);
  }
  assert.equal(portOf("http://localhost:65535"), 65535);
});

// The editor's address field starts from the origin of a picked row. An imported row that points
// elsewhere keeps its own address there (as typed), so the review shows it instead of the default.
test("originOf gives the typed http origin, also of a URL the tiles could not request", () => {
  assert.equal(originOf("http://127.0.0.1:18085/Sensor?action=Get&id=/a"), "http://127.0.0.1:18085");
  assert.equal(originOf("HTTP://LocalHost:8085"), "HTTP://LocalHost:8085");
  assert.equal(originOf("http://[::1]?x=1"), "http://[::1]");
  assert.equal(originOf("http://192.168.0.5:8085/x"), "http://192.168.0.5:8085");
  assert.equal(originOf("http://user@127.0.0.1:8085/x"), "http://user@127.0.0.1:8085");
  assert.equal(originOf("http://127.0.0.1:80a/x"), "http://127.0.0.1:80a");
  assert.equal(originOf("http://127.0.0.1:8085/a b"), "http://127.0.0.1:8085");
  for (const none of ["https://127.0.0.1:8085/", "127.0.0.1:8085", ""]) assert.equal(originOf(none), "", none);
  // A backslash anywhere keeps the URL from being requested, the origin is still its prefix
  assert.equal(isLoopbackUrl("http://localhost/\\"), false);
  assert.equal(portOf("http://localhost/\\"), null);
  assert.equal(originOf("http://localhost/\\"), "http://localhost");
});

test("rows from a damaged or hand-edited file are cleaned, not trusted", () => {
  for (const raw of [undefined, null, "rows", 3, { url: "x" }]) assert.deepEqual(normalizeDataRows(raw), []);
  const rows = normalizeDataRows([
    null,
    {},
    "http://127.0.0.1/",
    [],
    { label: "no url" },
    { url: 5 },
    { url: "http://127.0.0.1:8085/a", label: 7, pointer: null, unit: 1, decimals: 21, color: false, preset: { source: "lhm" } },
    { url: "http://127.0.0.1:8085/b", label: "B", pointer: "/v", unit: "°C", decimals: 1, color: "#FF0000", preset: { source: "lhm", sensorId: "/cpu/0" }, extra: { kept: true } },
    { url: "http://127.0.0.1:8085/c", decimals: 1.5 },
    { url: "http://127.0.0.1:8085/d", decimals: -1 },
  ]);
  assert.deepEqual(rows, [
    { url: "http://127.0.0.1:8085/a", label: "", pointer: "" },
    { url: "http://127.0.0.1:8085/b", label: "B", pointer: "/v", unit: "°C", decimals: 1, color: "#FF0000", preset: { source: "lhm", sensorId: "/cpu/0" }, extra: { kept: true } },
    { url: "http://127.0.0.1:8085/c", label: "", pointer: "" },
    { url: "http://127.0.0.1:8085/d", label: "", pointer: "" },
  ]);
  // A cleaned row formats without throwing (decimals outside 0-20 would).
  assert.equal(formatDataValue({ status: "ok", value: 1.25, message: null }, rows[0], "en"), "1.25");
});


const row = (url: string, pointer = "/value", extra: Partial<DataRow> = {}): DataRow => ({ label: "X", url, pointer, ...extra });
const tile = (rows: DataRow[], confirmed: boolean | undefined, intervalMs?: number): ButtonAction => ({
  type: "widget",
  kind: "data",
  rows,
  ...(confirmed === undefined ? {} : { confirmed }),
  ...(intervalMs === undefined ? {} : { intervalMs }),
});

test("poll targets come from confirmed data tiles only, one per url and pointer", () => {
  const a = "http://127.0.0.1:8085/a";
  const targets = collectDataTargets([
    tile([row(a, "/value", { preset: { source: "lhm", sensorId: "s" } }), row(a, "/min")], true, 10000),
    tile([row(a)], true, 5000),
    tile([row("http://127.0.0.1:9/imported")], false),
    tile([row("http://127.0.0.1:9/old-file")], undefined),
    { type: "widget", kind: "sys_stats", metrics: ["cpu_pct"] },
    tile([row("http://127.0.0.1:1/1"), row("http://127.0.0.1:1/2"), row("http://127.0.0.1:1/3"), row("http://127.0.0.1:1/4"), row("http://127.0.0.1:1/5")], true),
  ]);
  assert.deepEqual(
    targets.map((t) => [t.url, t.pointer, t.intervalMs, t.source]),
    [
      [a, "/value", 5000, "lhm"],
      [a, "/min", 10000, undefined],
      ["http://127.0.0.1:1/1", "/value", 2500, undefined],
      ["http://127.0.0.1:1/2", "/value", 2500, undefined],
      ["http://127.0.0.1:1/3", "/value", 2500, undefined],
      ["http://127.0.0.1:1/4", "/value", 2500, undefined],
    ]
  );
  assert.notEqual(dataKey(a, "/value"), dataKey(a, "/min"));
});

test("values show with unit and decimals, anything not ok as --", () => {
  const r = row("http://127.0.0.1:8085/x", "/value", { unit: "°C", decimals: 1 });
  assert.equal(formatDataValue({ status: "ok", value: 67.2500076, message: null }, r, "en"), "67.3°C");
  assert.equal(formatDataValue({ status: "ok", value: 1200, message: null }, { ...r, unit: "RPM", decimals: 0 }, "en"), "1,200 RPM");
  assert.equal(formatDataValue({ status: "ok", value: 33.4, message: null }, { ...r, unit: "%", decimals: undefined }, "en"), "33.4%");
  assert.equal(formatDataValue({ status: "ok", value: true, message: null }, r, "en"), "ON");
  assert.equal(formatDataValue({ status: "ok", value: "idle", message: null }, r, "en"), "idle");
  assert.equal(formatDataValue({ status: "unreachable", value: null, message: "timeout" }, r, "en"), "--");
  assert.equal(formatDataValue({ status: "missing", value: null, message: null }, r, "en"), "--");
  assert.equal(formatDataValue(undefined, r, "en"), "--");
});

test("a picked sensor becomes a row that keeps its source reference", () => {
  const item: SourceItem = {
    id: "/amdcpu/0/temperature/2",
    label: "Core (Tctl/Tdie)",
    kind: "Temperature",
    groupId: "/amdcpu/0",
    group: "Test CPU",
    display: "51.9 °C",
    unit: "°C",
    decimals: 1,
    url: "http://127.0.0.1:8085/Sensor?action=Get&id=/amdcpu/0/temperature/2",
    pointer: "/value",
  };
  assert.deepEqual(rowFromItem(item, "lhm"), {
    label: "Core",
    url: item.url,
    pointer: "/value",
    unit: "°C",
    decimals: 1,
    preset: { source: "lhm", sensorId: "/amdcpu/0/temperature/2" },
  });
  const noUnit = rowFromItem({ ...item, unit: null, decimals: null, label: "GPU Hot Spot Temperature" }, "lhm");
  assert.equal(noUnit.label, "GPU Hot Spot Tem");
  assert.equal("unit" in noUnit || "decimals" in noUnit, false);
  assert.equal(defaultRowLabel({ ...item, label: "GPU Hot Spot" }), "GPU Hot Spot");
  assert.equal(defaultRowLabel({ ...item, label: "Fan #1" }), "Fan #1");
});

test("a row color only paints the value: requests and text stay the same", () => {
  const row: DataRow = { label: "CPU", url: "http://127.0.0.1:8085/x", pointer: "/value", unit: "°C", decimals: 1 };
  const tile = (rows: DataRow[]) => ({ type: "widget", kind: "data", metrics: [], rows, confirmed: true }) as ButtonAction;
  const colored = { ...row, color: "#F472B6" };
  assert.deepEqual(collectDataTargets([tile([colored])]), collectDataTargets([tile([row])]));
  const state = { status: "ok" as const, value: 43.625, message: null };
  assert.equal(formatDataValue(state, colored, "en"), formatDataValue(state, row, "en"));
});

test("a hardware tile switches between the basic source (sys_stats) and data sources", () => {
  const basic = { type: "widget", kind: "sys_stats", metrics: ["cpu_pct", "gpu_temp"] } as const;
  const picked: DataRow = {
    label: "CPU", url: "http://127.0.0.1:8085/x", pointer: "/value",
    preset: { source: "lhm", sensorId: "/amdcpu/0/temperature/2" },
  };
  const typed: DataRow = { label: "VAL", url: "http://127.0.0.1:9000/", pointer: "/v" };

  // Basic -> LHM: an empty, confirmed data tile that keeps the basic items for the way back
  const lhm = switchHardwareSource(basic, "lhm");
  assert.deepEqual(lhm, { type: "widget", kind: "data", metrics: ["cpu_pct", "gpu_temp"], rows: [], intervalMs: 2500, confirmed: true });
  assert.equal(rowsLostBySwitch(basic, "lhm"), 0);

  // LHM <-> manual: same tile, rows kept
  const withRows = { ...lhm, rows: [picked, typed] };
  assert.equal(switchHardwareSource(withRows, MANUAL_SOURCE), withRows);
  assert.equal(rowsLostBySwitch(withRows, MANUAL_SOURCE), 0);

  // Data -> basic: the rows go (the editor asks first), the basic items come back
  assert.equal(rowsLostBySwitch(withRows, BASIC_SOURCE), 2);
  assert.deepEqual(switchHardwareSource(withRows, BASIC_SOURCE), basic);
  // An imported tile's rows and flag never ride along into sys_stats
  const imported = { ...withRows, confirmed: false };
  assert.equal("rows" in switchHardwareSource(imported, BASIC_SOURCE), false);
  // No basic items yet: the default pair
  assert.deepEqual(switchHardwareSource({ ...withRows, metrics: [] }, BASIC_SOURCE).metrics, ["cpu_pct", "ram_pct"]);

  // The source a saved tile opens with
  assert.equal(dataSourceOf([typed, picked], "lhm"), "lhm");
  assert.equal(dataSourceOf([typed], "lhm"), MANUAL_SOURCE);
  assert.equal(dataSourceOf([], "lhm"), "lhm");
});

test("a tile without rows shows as not set up even before it is allowed", () => {
  const notice = (rows: DataRow[], confirmed?: boolean) => {
    const t = tile(rows, confirmed);
    assert.ok(t.type === "widget");
    return dataTileNotice(t);
  };
  assert.equal(notice([], undefined), "noRows");
  assert.equal(notice([], false), "noRows");
  assert.equal(notice([row("http://127.0.0.1/")], undefined), "review");
  assert.equal(notice([row("http://127.0.0.1/")], true), null);
});

test("a row moves to another place and only the order changes", () => {
  const rows: DataRow[] = [
    { label: "A", url: "http://127.0.0.1:1/a", pointer: "/v", color: "#F87171" },
    { label: "B", url: "http://127.0.0.1:1/b", pointer: "/v", decimals: 1 },
    { label: "C", url: "http://127.0.0.1:1/c", pointer: "/v", unit: "%" },
  ];
  assert.deepEqual(moveItem(rows, 0, 2).map((r) => r.label), ["B", "C", "A"]);
  assert.deepEqual(moveItem(rows, 2, 0).map((r) => r.label), ["C", "A", "B"]);
  assert.deepEqual(moveItem(rows, 1, 2).map((r) => r.label), ["A", "C", "B"]);
  // Same objects, untouched: a moved row keeps every field
  assert.equal(moveItem(rows, 0, 2)[2], rows[0]);
  // Down twice from the top lands at the bottom
  assert.deepEqual(moveItem(moveItem(rows, 0, 1), 1, 2).map((r) => r.label), ["B", "C", "A"]);
  // Out of range or in place: the same list back
  [[0, 0], [0, 3], [-1, 1], [3, 0]].forEach(([from, to]) => assert.equal(moveItem(rows, from, to), rows));
  assert.deepEqual(rows.map((r) => r.label), ["A", "B", "C"]);
});

// 0.4.0 review (Fable L6, Neon L-3): the editor reads each row's number once, a row that failed is
// not asked again on every reorder, and a tile under review reads only rows added since it opened
test("the editor reads a row's number once, and on a tile under review only new rows", () => {
  const row = (n: string, url = `http://127.0.0.1:8085/${n}`): DataRow => ({ label: n, url, pointer: "/v" });
  const rows = [row("a"), row("b"), row("a"), row("bad", "http://example.com/x")];
  assert.deepEqual(rowsToRead(rows, new Set(), null).map((r) => r.label), ["a", "b"], "valid rows, each once");
  // "b" was asked before (it may have failed): not again, whatever the order
  const asked = new Set([dataKey(rows[1].url, "/v")]);
  assert.deepEqual(rowsToRead([...rows].reverse(), asked, null).map((r) => r.label), ["a"]);
  // Under review: only rows that were not on the tile when the editor opened
  const held = new Set([dataKey(rows[0].url, "/v")]);
  assert.deepEqual(rowsToRead([...rows, row("c")], new Set(), held).map((r) => r.label), ["b", "c"]);
});
