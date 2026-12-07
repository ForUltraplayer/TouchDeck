// @file actionCompat.test.ts
// @brief Tiles from a newer version: unknown action types, widget kinds and multi steps are
//        wrapped on load (pages and vault), known ones are left alone, wrapping twice changes
//        nothing, and unwrapping gives back exactly what the backend sent.

import assert from "node:assert/strict";
import { test } from "node:test";
import { isUnknownAction, unwrapConfig, wrapConfig } from "../src/actionCompat.ts";
import type { ButtonAction, ButtonItem, DeckConfig } from "../src/types.ts";

const item = (id: string, action: unknown): ButtonItem => ({
  id, label: id, showLabel: true, fontSize: 13, textColor: "#FFFFFF", bgColor: null, bgOpacity: null,
  iconPath: null, action: action as ButtonAction,
});

const folder = {
  type: "deck_folder", name: "Tools", depth: 1, ratio: 0.5,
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
