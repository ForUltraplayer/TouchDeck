// @file actionCompat.test.ts
// @brief Tiles from a newer version: unknown action types, widget kinds and multi steps are
//        wrapped on load (pages, vault and inside tile folders), known ones are left alone,
//        wrapping twice changes nothing, and unwrapping gives back exactly what the backend sent.
//        The known lists match the backend's.

import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { isUnknownAction, KNOWN_ACTION_TYPES, KNOWN_WIDGET_KINDS, unwrapConfig, wrapConfig } from "../src/actionCompat.ts";
import type { ButtonAction, ButtonItem, DeckConfig } from "../src/types.ts";

const item = (id: string, action: unknown): ButtonItem => ({
  id, label: id, showLabel: true, fontSize: 13, textColor: "#FFFFFF", bgColor: null, bgOpacity: null,
  iconPath: null, action: action as ButtonAction,
});

// An unknown container type; deck_folder played this part until 0.4.0 made it known
const folder = {
  type: "deck_carousel", name: "Tools", depth: 1, ratio: 0.5,
  slots: { "0": item("in1", { type: "url", url: "https://example.com" }) },
};
const graph = { type: "widget", kind: "graph", series: [1, 2] };
const multiUnknown = {
  type: "multi",
  steps: [
    { action: { type: "media", command: "next" }, delayMs: 0 },
    { action: { type: "macro", keys: ["A"] }, delayMs: 10 },
  ],
};
const multiKnown = { type: "multi", steps: [{ action: { type: "media", command: "next" }, delayMs: 0 }] };
const dataTile = { type: "widget", kind: "data", rows: [], confirmed: true };

const wire = (): DeckConfig =>
  ({
    version: 1,
    window: {}, grid: {}, theme: {},
    pages: [
      { id: "p1", name: "a", slots: { "0": item("f", folder), "1": item("u", { type: "url", url: "x" }), "2": item("d", dataTile) } },
      { id: "p2", name: "b", slots: { "3": item("g", graph), "4": item("mk", multiKnown) } },
    ],
    vault: [item("m", multiUnknown)],
  }) as unknown as DeckConfig;

test("the rule matches the backend: unknown types, widget kinds and multi steps only", () => {
  assert.equal(isUnknownAction(folder), true);
  assert.equal(isUnknownAction(graph), true);
  assert.equal(isUnknownAction(multiUnknown), true);
  assert.equal(isUnknownAction(multiKnown), false);
  assert.equal(isUnknownAction(dataTile), false);
  ["app", "folder", "url", "media", "volume", "audio_device", "hotkey", "page", "discord"].forEach((type) =>
    assert.equal(isUnknownAction({ type }), false, type),
  );
  ["clock", "sys_stats", "now_playing", "stock"].forEach((kind) =>
    assert.equal(isUnknownAction({ type: "widget", kind }), false, kind),
  );
  // No type is not "unknown": the backend already rejects such a config as broken
  assert.equal(isUnknownAction({ url: "x" }), false);
});

test("loading wraps unknown tiles in pages and the vault and leaves known ones as they are", () => {
  const cfg = wrapConfig(wire());
  const kinds = (c: DeckConfig) => [
    ...c.pages.flatMap((p) => Object.values(p.slots).map((b) => b.action.type)),
    ...(c.vault ?? []).map((b) => b.action.type),
  ];
  assert.deepEqual(kinds(cfg), ["unsupported", "url", "widget", "unsupported", "multi", "unsupported"]);
  const f = cfg.pages[0].slots["0"].action;
  assert.ok(f.type === "unsupported");
  assert.deepEqual(f.raw, folder);
  assert.deepEqual(cfg.pages[0].slots["2"].action, dataTile);
});

test("unwrapping gives back what the backend sent, and wrapping twice changes nothing", () => {
  const once = wrapConfig(wire());
  assert.deepEqual(wrapConfig(once), once);
  assert.deepEqual(unwrapConfig(once), wire());
  assert.deepEqual(unwrapConfig(wrapConfig(once)), wire());
  // A copied tile (duplicate, vault move) keeps the original action
  const copy = structuredClone(once.pages[0].slots["0"]);
  assert.deepEqual(unwrapConfig({ ...once, vault: [copy] }).vault?.[0].action, folder);
});

test("loading cleans the rows of data tiles in pages and the vault", () => {
  const bad = { type: "widget", kind: "data", confirmed: true, rows: [null, { url: 1 }, { url: "http://127.0.0.1/", label: "A", decimals: 99 }] };
  const noRows = { type: "widget", kind: "data" };
  const cfg = wrapConfig({
    ...wire(),
    pages: [{ id: "p1", name: "a", slots: { "0": item("b", bad), "1": item("n", noRows) } }],
    vault: [item("v", bad)],
  } as unknown as DeckConfig);
  const clean = { ...bad, rows: [{ url: "http://127.0.0.1/", label: "A", pointer: "" }] };
  assert.deepEqual(cfg.pages[0].slots["0"].action, clean);
  assert.deepEqual(cfg.pages[0].slots["1"].action, { ...noRows, rows: [] });
  assert.deepEqual(cfg.vault?.[0].action, clean);
});

// A known tile folder holding an unknown tile, a data tile with bad rows and a nested folder
const tileFolder = {
  type: "deck_folder", autoReturn: "off",
  slots: {
    "0": item("in-graph", graph),
    "1": item("in-data", { type: "widget", kind: "data", confirmed: true, rows: [null] }),
    "2": item("in-sub", { type: "deck_folder", slots: { "5": item("deep", multiUnknown) } }),
    "3": item("in-url", { type: "url", url: "https://example.com" }),
  },
};

test("a tile folder stays known and every tile inside is wrapped on its own, at any level", () => {
  assert.equal(isUnknownAction(tileFolder), false);
  const sent = { ...wire(), pages: [{ id: "p1", name: "a", slots: { "0": item("f", tileFolder) } }], vault: [item("vf", tileFolder)] } as unknown as DeckConfig;
  const cfg = wrapConfig(sent);
  for (const f of [cfg.pages[0].slots["0"].action, cfg.vault?.[0].action]) {
    assert.ok(f?.type === "deck_folder");
    assert.equal((f as unknown as { autoReturn: string }).autoReturn, "off");
    assert.deepEqual(f.slots["0"].action, { type: "unsupported", raw: graph });
    assert.deepEqual(f.slots["1"].action, { type: "widget", kind: "data", confirmed: true, rows: [] });
    const sub = f.slots["2"].action;
    assert.ok(sub.type === "deck_folder");
    assert.deepEqual(sub.slots["5"].action, { type: "unsupported", raw: multiUnknown });
    assert.deepEqual(f.slots["3"].action, { type: "url", url: "https://example.com" });
  }
  // Wrapping twice changes nothing; unwrapping sends the unknown tiles back exactly as read
  assert.deepEqual(wrapConfig(cfg), cfg);
  const back = unwrapConfig(cfg);
  const backFolder = back.pages[0].slots["0"].action as unknown as typeof tileFolder;
  assert.deepEqual(backFolder.slots["0"].action, graph);
  assert.deepEqual(backFolder.slots["2"].action, tileFolder.slots["2"].action);
});

// A type known on one side only loads as unsupported there: a tile the other side can run, or
// one it cannot, would change shape on a round trip through the webview.
test("the known action types and widget kinds are the same lists as in config.rs", () => {
  const rust = readFileSync(new URL("../src-tauri/src/config.rs", import.meta.url), "utf8");
  const list = (name: string) => {
    const body = new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\];`).exec(rust)?.[1] ?? "";
    return Array.from(body.matchAll(/"([^"]*)"/g), (m) => m[1]).sort();
  };
  const types = list("KNOWN_ACTION_TYPES");
  const kinds = list("KNOWN_WIDGET_KINDS");
  // Guards against a regex that finds nothing on both sides
  assert.ok(types.includes("deck_folder") && types.includes("widget"), types.join());
  assert.ok(kinds.includes("data") && kinds.includes("clock"), kinds.join());
  assert.deepEqual([...KNOWN_ACTION_TYPES].sort(), types);
  assert.deepEqual([...KNOWN_WIDGET_KINDS].sort(), kinds);
});

test("app actions with and without noWindowWait pass through wrapConfig and unwrapConfig unchanged", () => {
  const legacyApp = { type: "app", exe: "C:\\Windows\\notepad.exe" };
  const immediateApp = { type: "app", exe: "C:\\tools\\tapo-toggle-silent.exe", noWindowWait: true };
  const cfg = {
    ...wire(),
    pages: [{ id: "p1", name: "a", slots: { "0": item("legacy", legacyApp), "1": item("silent", immediateApp) } }],
    vault: [],
  } as unknown as DeckConfig;

  const wrapped = wrapConfig(cfg);
  assert.deepEqual(wrapped.pages[0].slots["0"].action, legacyApp);
  assert.deepEqual(wrapped.pages[0].slots["1"].action, immediateApp);
  assert.deepEqual(unwrapConfig(wrapped), cfg);
});
