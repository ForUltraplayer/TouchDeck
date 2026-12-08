// @file sensorPicker.test.ts
// @brief Sensor picker rules from the built-in lhm.json (self-written sensor lists, ids as
//        LibreHardwareMonitor 0.9.6 gives them): device classes, idle devices hidden by default,
//        the list filters, and the picked count on each device tab.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  deviceOf,
  filterGroups,
  groupItems,
  isIdleDisplay,
  OTHER_DEVICE,
  pickedPerDevice,
  type DataSourceDef,
  type SourceItem,
} from "../src/dataTile.ts";

const lhm: DataSourceDef = JSON.parse(readFileSync(new URL("../src-tauri/src/sources/lhm.json", import.meta.url), "utf8"));

const item = (groupId: string, label: string, kind: string, display: string | null = "1.0", group = groupId): SourceItem => ({
  id: `${groupId}/${kind.toLowerCase()}/${label}`,
  label,
  kind,
  groupId,
  group,
  display,
  unit: null,
  decimals: null,
  url: `http://127.0.0.1:8085/Sensor?action=Get&id=${groupId}/${label}`,
  pointer: "/value",
});

test("devices come from group id prefixes, anything else is other", () => {
  const cases: [string, string][] = [
    ["/amdcpu/0", "cpu"],
    ["/gpu-intel-integrated/0", "gpu"],
    ["/memory/dimm/1", "memory"],
    ["/vram", "memory"],
    ["/lpc/test/0", "board"],
    ["/nvme/2", "storage"],
    ["/nic/%7B00000000-0000-0000-0000-000000000001%7D", "network"],
    ["/aquacomputer/test/0", OTHER_DEVICE],
    // A prefix matches whole path segments only
    ["/ramdisk/0", OTHER_DEVICE],
  ];
  cases.forEach(([id, device]) => assert.equal(deviceOf(id, lhm.devices), device, id));
});

test("idle values: none, dash, or a number reading zero", () => {
  [null, "", " - ", "0", "0.0 KB/s", "0,0 %", "0.000 GB"].forEach((d) => assert.equal(isIdleDisplay(d), true, String(d)));
  ["0.1 %", "-3.0 °C", "1,5 %", "Yes"].forEach((d) => assert.equal(isIdleDisplay(d), false, d));
});

const network = [
  item("/nic/a", "Network Utilization", "Load", "0.3 %", "Ethernet"),
  item("/nic/a", "Download Speed", "Throughput", "1.2 KB/s", "Ethernet"),
  item("/nic/b", "Network Utilization", "Load", "0.0 %", "Wi-Fi 2"),
  item("/nic/b", "Download Speed", "Throughput", "0.0 KB/s", "Wi-Fi 2"),
  item("/nic/c", "Network Utilization", "Load", null, "Wi-Fi 3"),
];
const all = [item("/amdcpu/0", "CPU Total", "Load", "12.0 %", "Test CPU"), ...network];
const none = () => false;
const base = { query: "", device: null, type: null, showAll: false };
const names = (r: ReturnType<typeof filterGroups>) => r.shown.map((g) => `${g.name}:${g.items.length}`);

test("idle devices are hidden until all are shown, unless they hold a pick", () => {
  const groups = groupItems(all, lhm.devices);
  assert.deepEqual(groups.map((g) => [g.name, g.device, g.idle]), [
    ["Test CPU", "cpu", false],
    ["Ethernet", "network", false],
    ["Wi-Fi 2", "network", true],
    ["Wi-Fi 3", "network", true],
  ]);
  const hidden = filterGroups(groups, base, none);
  assert.deepEqual(names(hidden), ["Test CPU:1", "Ethernet:2"]);
  assert.equal(hidden.idle, 2);
  const shownAll = filterGroups(groups, { ...base, showAll: true }, none);
  assert.deepEqual(names(shownAll), ["Test CPU:1", "Ethernet:2", "Wi-Fi 2:2", "Wi-Fi 3:1"]);
  // The toggle's count stays the same when it is on
  assert.equal(shownAll.idle, 2);
  const picked = filterGroups(groups, base, (i) => i.groupId === "/nic/b");
  assert.deepEqual(names(picked), ["Test CPU:1", "Ethernet:2", "Wi-Fi 2:2"]);
  assert.equal(picked.idle, 1);
});

test("device, type and text filters combine", () => {
  const groups = groupItems(all, lhm.devices);
  assert.deepEqual(names(filterGroups(groups, { ...base, device: "network" }, none)), ["Ethernet:2"]);
  assert.deepEqual(names(filterGroups(groups, { ...base, type: "Load" }, none)), ["Test CPU:1", "Ethernet:1"]);
  assert.deepEqual(names(filterGroups(groups, { ...base, query: "ethernet speed" }, none)), []);
  assert.deepEqual(names(filterGroups(groups, { ...base, query: "SPEED" }, none)), ["Ethernet:1"]);
  assert.deepEqual(names(filterGroups(groups, { ...base, device: "cpu", type: "Throughput" }, none)), []);
  // The idle count follows the chosen device
  assert.equal(filterGroups(groups, { ...base, device: "cpu" }, none).idle, 0);
});

test("device tabs count picks over the whole list, filters and idle hiding aside", () => {
  const groups = groupItems(all, lhm.devices);
  const picked = new Set(["/amdcpu/0", "/nic/b"]);
  // One CPU item, two items of an idle Wi-Fi adapter the default filter would hide
  assert.deepEqual(pickedPerDevice(groups, (i) => picked.has(i.groupId)), { cpu: 1, network: 2 });
  // Nothing picked: no tab gets a count
  assert.deepEqual(pickedPerDevice(groups, none), {});
});
