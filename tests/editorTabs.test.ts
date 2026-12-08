// @file editorTabs.test.ts
// @brief Button editor layout: tabs per tile type, the opening tab of an imported data tile,
//        falling back when a tab goes away, and the action type cards covering every type.

import assert from "node:assert/strict";
import { test } from "node:test";
import { CARD_GROUPS, cardOf, clampTab, initialTab, isWidgetCard, visibleTabs } from "../src/editorTabs.ts";
import type { ButtonAction } from "../src/types.ts";

const app: ButtonAction = { type: "app", exe: "C:\\a.exe" };
const basic: ButtonAction = { type: "widget", kind: "sys_stats", metrics: ["cpu_pct"] };
const row = { label: "CPU", url: "http://127.0.0.1:8085/data.json", pointer: "/0" };
const data = (confirmed?: boolean, rows = [row]): ButtonAction => ({ type: "widget", kind: "data", rows, confirmed });

test("tabs follow the tile type", () => {
  assert.deepEqual(visibleTabs(app, true), ["action", "look", "manage"]);
  assert.deepEqual(visibleTabs(basic, true), ["action", "data", "look", "manage"]);
  assert.deepEqual(visibleTabs(data(true), true), ["action", "data", "rows", "look", "manage"]);
  assert.deepEqual(visibleTabs({ type: "widget", kind: "clock" }, true), ["action", "look", "manage"]);
  assert.deepEqual(visibleTabs({ type: "widget", kind: "stock", market: "krx", symbol: "005930" }, true), [
    "action",
    "look",
    "manage",
  ]);
  assert.deepEqual(visibleTabs({ type: "deck_folder", slots: {} }, true), ["action", "look", "manage"]);
  assert.deepEqual(visibleTabs({ type: "unsupported", raw: { type: "deck_carousel" } }, true), [
    "action",
    "look",
    "manage",
  ]);
});

test("a new tile has no manage tab", () => {
  assert.deepEqual(visibleTabs(app, false), ["action", "look"]);
  assert.deepEqual(visibleTabs(data(true), false), ["action", "data", "rows", "look"]);
});

test("an imported data tile under review opens on the data tab", () => {
  assert.equal(initialTab(data(undefined)), "data");
  assert.equal(initialTab(data(false)), "data");
  assert.equal(initialTab(data(true)), "action");
  // No rows: nothing to review, set up like a new tile
  assert.equal(initialTab(data(undefined, [])), "action");
  assert.equal(initialTab(app), "action");
});

test("a tab the tile lost falls back to the action tab", () => {
  assert.equal(clampTab("rows", visibleTabs(basic, true)), "action");
  assert.equal(clampTab("data", visibleTabs(app, true)), "action");
  assert.equal(clampTab("look", visibleTabs(app, true)), "look");
  assert.equal(clampTab("manage", visibleTabs(app, false)), "action");
});

test("every action type and info tile kind has exactly one card", () => {
  const cards = CARD_GROUPS.flatMap((g) => g.cards);
  assert.equal(new Set(cards).size, cards.length);
  const types: ButtonAction["type"][] = [
    "app", "folder", "url", "volume", "media", "audio_device", "discord", "hotkey", "multi", "page", "deck_folder",
  ];
  types.forEach((type) => assert.ok(cards.includes(type as never), type));
  ["clock", "sys_stats", "now_playing", "stock"].forEach((kind) => assert.ok(cards.includes(kind as never), kind));
  assert.equal(cards.length, types.length + 4);
  assert.deepEqual(cards.filter(isWidgetCard), ["clock", "sys_stats", "now_playing", "stock"]);
});

test("the picked card matches the tile", () => {
  assert.equal(cardOf(app), "app");
  assert.equal(cardOf(basic), "sys_stats");
  assert.equal(cardOf(data(true)), "sys_stats");
  assert.equal(cardOf({ type: "widget", kind: "now_playing" }), "now_playing");
  assert.equal(cardOf({ type: "deck_folder", slots: {} }), "deck_folder");
  assert.equal(cardOf({ type: "unsupported", raw: {} }), null);
});
