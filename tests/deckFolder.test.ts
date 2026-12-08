// @file deckFolder.test.ts
// @brief Tile folders: resolving and updating a path, the stale-path fallback, the depth limit,
//        copies with fresh ids, the location list, copy or move between page grids and folders
//        without a folder ever landing inside itself, vault take-out and placing, and the page
//        shown after a page delete.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  allTiles,
  cloneWithNewIds,
  countInside,
  firstFreeSlot,
  fitsAtDepth,
  folderHeight,
  folderNames,
  listLocations,
  MAX_FOLDER_DEPTH,
  mapTilesDeep,
  pageAfterDelete,
  pathInto,
  placeTile,
  slotsAtPath,
  takeFromVault,
  transferTargets,
  transferTile,
  updateSlotsAtPath,
  validPath,
} from "../src/deckFolder.ts";
import type { ButtonAction, ButtonItem, DeckPage } from "../src/types.ts";

const tile = (id: string, action: ButtonAction = { type: "url", url: `https://${id}` }): ButtonItem => ({
  id, label: id, showLabel: true, fontSize: 13, textColor: "#FFFFFF", bgColor: null, bgOpacity: null, iconPath: null, action,
});
const folder = (id: string, slots: Record<string, ButtonItem>) => tile(id, { type: "deck_folder", slots });

// A chain of `levels` folders f1 > f2 > ..., each holding a tile in slot 0 and the next folder in slot 1
const chain = (levels: number, from = 1): ButtonItem =>
  folder(`f${from}`, {
    "0": tile(`t${from}`),
    ...(levels > 1 ? { "1": chain(levels - 1, from + 1) } : {}),
  });

const pages = (): DeckPage[] => [
  { id: "p1", name: "Main", slots: { "0": tile("a"), "2": folder("tools", { "0": tile("b"), "1": folder("sub", { "3": tile("c") }) }) } },
  { id: "p2", name: "Media", slots: { "0": tile("d") } },
];

test("a path resolves to the folder's slots, and a broken path to null", () => {
  const p = pages()[0].slots;
  assert.equal(slotsAtPath(p, []), p);
  assert.deepEqual(Object.keys(slotsAtPath(p, ["2"]) ?? {}), ["0", "1"]);
  assert.deepEqual(Object.keys(slotsAtPath(p, ["2", "1"]) ?? {}), ["3"]);
  assert.equal(slotsAtPath(p, ["0"]), null, "a plain tile is not a folder");
  assert.equal(slotsAtPath(p, ["9"]), null);
  assert.equal(slotsAtPath(p, ["2", "0"]), null);
});

test("a stale path falls back to the deepest folder that still exists", () => {
  const p = pages()[0].slots;
  assert.deepEqual(validPath(p, ["2", "1"]), ["2", "1"]);
  assert.deepEqual(validPath(p, ["2", "1", "3"]), ["2", "1"]);
  assert.deepEqual(validPath(p, ["2", "7", "1"]), ["2"]);
  assert.deepEqual(validPath(p, ["5"]), []);
  assert.deepEqual(folderNames(pages()[0], ["2", "1", "9"], "?"), ["Main", "tools", "sub"]);
});

test("updating at a path copies only the folders on the way and keeps unknown folder fields", () => {
  const before = pages()[0].slots;
  (before["2"].action as unknown as Record<string, unknown>).autoReturn = "off";
  const after = updateSlotsAtPath(before, ["2", "1"], (s) => ({ ...s, "4": tile("new") }));
  assert.deepEqual(Object.keys(slotsAtPath(after, ["2", "1"]) ?? {}), ["3", "4"]);
  assert.equal(after["0"], before["0"], "untouched tiles are shared");
  assert.notEqual(after["2"], before["2"]);
  assert.equal((after["2"].action as unknown as Record<string, unknown>).autoReturn, "off");
  assert.deepEqual(Object.keys(slotsAtPath(before, ["2", "1"]) ?? {}), ["3"], "the input is not changed");
  assert.equal(updateSlotsAtPath(before, ["0"], () => ({})), before, "an invalid path changes nothing");
});

test("the depth limit matches the backend's", () => {
  const rust = readFileSync(new URL("../src-tauri/src/config.rs", import.meta.url), "utf8");
  assert.equal(Number(/pub const MAX_FOLDER_DEPTH: usize = (\d+);/.exec(rust)?.[1]), MAX_FOLDER_DEPTH);
  assert.equal(MAX_FOLDER_DEPTH, 20);
});

test("heights, the depth limit and deep counts", () => {
  const max = MAX_FOLDER_DEPTH;
  assert.equal(folderHeight(tile("x")), 0);
  assert.equal(folderHeight(folder("e", {})), 1);
  assert.equal(folderHeight(chain(max)), max);
  assert.equal(fitsAtDepth(chain(max), 0), true);
  assert.equal(fitsAtDepth(chain(max), 1), false);
  assert.equal(fitsAtDepth(folder("e", {}), max - 1), true);
  assert.equal(fitsAtDepth(folder("e", {}), max), false);
  assert.equal(fitsAtDepth(tile("x"), max), true, "plain tiles go anywhere");
  assert.equal(countInside(chain(3)), 5);
  assert.equal(allTiles(pages()[0].slots).length, 5);
});

test("a copy gets fresh ids for itself and every tile inside", () => {
  let n = 0;
  const copy = cloneWithNewIds(chain(3), () => `n${++n}`);
  const ids = [copy.id, ...allTiles({ x: copy }).slice(1).map((t) => t.id)];
  assert.equal(new Set(ids).size, ids.length);
  assert.ok(ids.every((id) => id.startsWith("n")));
  assert.equal(folderHeight(copy), 3);
  const relabeled = mapTilesDeep({ x: chain(2) }, (t) => ({ ...t, label: t.label.toUpperCase() }));
  assert.deepEqual(allTiles(relabeled).map((t) => t.label), ["F1", "T1", "F2", "T2"]);
});

test("free slots and the location list", () => {
  assert.equal(firstFreeSlot({ "0": tile("a"), "2": tile("b") }, 4), 1);
  assert.equal(firstFreeSlot({ "0": tile("a"), "1": tile("b") }, 2), null);
  const locs = listLocations(pages(), "?").map((l) => `${l.pageIndex}:${l.path.join("/")}:${l.names.join(">")}`);
  assert.deepEqual(locs, ["0::Main", "0:2:Main>tools", "0:2/1:Main>tools>sub", "1::Media"]);
});

test("transfer targets leave out the tile's own grid, its own folder tree and places too deep", () => {
  const ps = pages();
  const key = (l: { pageIndex: number; path: string[] }) => `${l.pageIndex}:${l.path.join("/")}`;
  // The tools folder (height 2) on the page grid: not into itself or its subfolder
  assert.deepEqual(transferTargets(ps, { pageIndex: 0, path: [] }, "2", "?").map(key), ["1:"]);
  // A plain tile inside tools: anywhere else
  assert.deepEqual(transferTargets(ps, { pageIndex: 0, path: ["2"] }, "0", "?").map(key), ["0:", "0:2/1", "1:"]);
  // A folder one level short of the limit fits only in grids at level 1
  const deep: DeckPage[] = [{ id: "p", name: "P", slots: { "0": chain(MAX_FOLDER_DEPTH - 1), "1": chain(2, 100) } }];
  assert.deepEqual(transferTargets(deep, { pageIndex: 0, path: [] }, "0", "?").map(key), ["0:1"]);
  assert.deepEqual(transferTargets(ps, { pageIndex: 0, path: [] }, "9", "?"), []);
});

test("moving into and out of folders keeps ids, copying gives new ones, and the limits hold", () => {
  const ps = pages();
  // Out of a subfolder to the page grid
  const out = transferTile(ps, { pageIndex: 0, path: ["2", "1"] }, "3", { pageIndex: 0, path: [] }, 4, true, () => "x");
  assert.ok(out.ok);
  assert.equal(out.slot, 1);
  assert.equal(out.pages[0].slots["1"].id, "c");
  assert.deepEqual(slotsAtPath(out.pages[0].slots, ["2", "1"]), {});
  // Into a folder on another page, as a copy
  const copy = transferTile(ps, { pageIndex: 1, path: [] }, "0", { pageIndex: 0, path: ["2"] }, 4, false, () => "copy");
  assert.ok(copy.ok);
  assert.equal(slotsAtPath(copy.pages[0].slots, ["2"])?.["2"].id, "copy");
  assert.equal(copy.pages[1].slots["0"].id, "d", "a copy leaves the source");
  // A whole folder moves with its tiles
  const moved = transferTile(ps, { pageIndex: 0, path: [] }, "2", { pageIndex: 1, path: [] }, 4, true, () => "x");
  assert.ok(moved.ok);
  assert.equal(allTiles(moved.pages[1].slots).length, 5);
  assert.equal(moved.pages[0].slots["2"], undefined);
  // Never into itself, never past the limit, never into a full grid
  assert.deepEqual(
    transferTile(ps, { pageIndex: 0, path: [] }, "2", { pageIndex: 0, path: ["2", "1"] }, 4, true, () => "x"),
    { ok: false, reason: "inside" },
  );
  const deep: DeckPage[] = [{ id: "p", name: "P", slots: { "0": chain(MAX_FOLDER_DEPTH), "1": folder("one", {}) } }];
  // Path to the grid of the folder at a level: "0" for level 1, then "1" per level below
  const pathTo = (level: number) => ["0", ...Array<string>(level - 1).fill("1")];
  assert.deepEqual(
    transferTile(deep, { pageIndex: 0, path: [] }, "1", { pageIndex: 0, path: pathTo(MAX_FOLDER_DEPTH) }, 4, true, () => "x"),
    { ok: false, reason: "depth" },
  );
  assert.ok(transferTile(deep, { pageIndex: 0, path: [] }, "1", { pageIndex: 0, path: pathTo(MAX_FOLDER_DEPTH - 1) }, 4, true, () => "x").ok);
  const full: DeckPage[] = [{ id: "p", name: "P", slots: { "0": tile("a"), "1": folder("f", { "0": tile("b") }) } }];
  assert.deepEqual(
    transferTile(full, { pageIndex: 0, path: [] }, "0", { pageIndex: 0, path: ["1"] }, 1, true, () => "x"),
    { ok: false, reason: "full" },
  );
});

// 0.4.0 review (Neon M-4, Fable L9): a hand-edited or older file may repeat an id; taking one entry
// out of the vault or deleting it removes that entry only.
test("taking an entry out of the vault removes that one entry, even when ids repeat", () => {
  const vault = [tile("dup"), folder("dup", { "0": tile("x") }), tile("other")];
  const second = takeFromVault(vault, 1, "dup");
  assert.equal(second.item, vault[1]);
  assert.deepEqual(second.vault, [vault[0], vault[2]]);
  // An index that no longer holds the id falls back to the first entry with it
  const shifted = takeFromVault(vault, 2, "dup");
  assert.deepEqual(shifted.vault, [vault[1], vault[2]]);
  assert.deepEqual(takeFromVault(vault, 0, "gone"), { vault, item: null });
  // What the delete confirm counts: the tiles inside the entry taken
  assert.equal(countInside(second.item!), 1);
});

// 0.4.0 review (Fable T9): a stored tile placed on a grid, the tile it covers going to the vault
test("placing a vault entry takes only it out, sends the covered tile to the vault and keeps the limit", () => {
  const ps = pages();
  const vault = [tile("v"), tile("v"), tile("w")];
  const placed = placeTile(ps, vault, { pageIndex: 0, path: [] }, 0, vault[1], { index: 1, id: "v" });
  assert.ok(placed);
  assert.equal(placed.pages[0].slots["0"], vault[1]);
  assert.equal(placed.displaced?.id, "a");
  assert.deepEqual(placed.vault.map((v) => v.id), ["v", "w", "a"]);
  // A preset (not from the vault) into a free slot of a folder
  const preset = placeTile(ps, vault, { pageIndex: 0, path: ["2"] }, 5, tile("new"), null);
  assert.ok(preset);
  assert.equal(slotsAtPath(preset.pages[0].slots, ["2"])?.["5"].id, "new");
  assert.equal(preset.displaced, null);
  assert.equal(preset.vault, vault);
  // A folder too tall for the grid stays in the vault
  const deep: DeckPage[] = [{ id: "p", name: "P", slots: { "0": chain(MAX_FOLDER_DEPTH - 1) } }];
  const pathTo = (level: number) => ["0", ...Array<string>(level - 1).fill("1")];
  const tall = folder("tall", { "0": folder("inner", {}) });
  assert.equal(placeTile(deep, [tall], { pageIndex: 0, path: pathTo(MAX_FOLDER_DEPTH - 1) }, 5, tall, { index: 0, id: "tall" }), null);
  assert.ok(placeTile(deep, [tall], { pageIndex: 0, path: pathTo(MAX_FOLDER_DEPTH - 2) }, 5, tall, { index: 0, id: "tall" }));
});

// 0.4.0 review (Fable T9): opening a folder adds its slot to the path, never past the limit
test("a folder opens one level down, but not from a grid at the limit", () => {
  assert.deepEqual(pathInto([], "3"), ["3"]);
  assert.deepEqual(pathInto(["1", "2"], "0"), ["1", "2", "0"]);
  assert.equal(pathInto(Array<string>(MAX_FOLDER_DEPTH).fill("0"), "1"), null);
});

// 0.4.0 review (Fable T9): a tile dragged onto a path crumb moves up to that level
test("a tile moves up to an ancestor folder or the page grid and keeps its id", () => {
  const ps = pages();
  const up = transferTile(ps, { pageIndex: 0, path: ["2", "1"] }, "3", { pageIndex: 0, path: ["2"] }, 4, true, () => "x");
  assert.ok(up.ok);
  assert.equal(slotsAtPath(up.pages[0].slots, ["2"])?.[String(up.slot)].id, "c");
  assert.deepEqual(slotsAtPath(up.pages[0].slots, ["2", "1"]), {});
});

// 0.4.0 review (Neon M-6): deleting the open page, or one before it, puts another grid under the
// same index, so the page is switched to (which also leaves the folder that was open)
test("the page shown after a page delete", () => {
  // Open page 3 of 5
  assert.equal(pageAfterDelete(3, 1, 5), 2, "a page before it: same page, one index lower");
  assert.equal(pageAfterDelete(3, 3, 5), 3, "the open page: the next one takes its index");
  assert.equal(pageAfterDelete(4, 4, 5), 3, "the open last page: the one before it");
  assert.equal(pageAfterDelete(3, 4, 5), null, "a page after it: nothing changes");
});
