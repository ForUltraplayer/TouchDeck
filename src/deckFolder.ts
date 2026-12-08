/**
 * @file deckFolder.ts
 * @brief Tile folders: a deck_folder tile holds a grid of its own tiles, so a page is a tree.
 *        A location is a page plus a path of slot keys from the page grid down to the open
 *        folder. These pure helpers resolve, update and list locations, and check the depth
 *        limit, so the deck, the editor and the poller share one view of the tree.
 */
import type { ButtonAction, ButtonItem, DeckPage } from "./types";

// Same limit as MAX_FOLDER_DEPTH in src-tauri/src/config.rs (tests/deckFolder.test.ts compares
// the two): a folder on a page is level 1, and a folder at this level holds no further folders.
// Never shown as a number: at the limit, making or moving a folder there is off, with a line saying why.
export const MAX_FOLDER_DEPTH = 20;

export type Slots = Record<string, ButtonItem>;
export type FolderAction = Extract<ButtonAction, { type: "deck_folder" }>;
export type FolderItem = ButtonItem & { action: FolderAction };

export const isFolder = (item: ButtonItem | undefined): item is FolderItem => item?.action.type === "deck_folder";

// Slots of the folder at `path` below `slots`, or null when a key on the way is not a folder
export const slotsAtPath = (slots: Slots, path: readonly string[]): Slots | null =>
  path.reduce<Slots | null>((cur, key) => {
    const item = cur?.[key];
    return isFolder(item) ? item.action.slots : null;
  }, slots);

// The longest start of `path` that still leads to folders (a folder may have been deleted,
// moved or replaced since the path was taken)
export const validPath = (slots: Slots, path: readonly string[]): string[] => {
  const out: string[] = [];
  let cur = slots;
  for (const key of path) {
    const item = cur[key];
    if (!isFolder(item)) break;
    out.push(key);
    cur = item.action.slots;
  }
  return out;
};

// `slots` with the folder at `path` replaced by f(its slots); unchanged when the path is invalid
export const updateSlotsAtPath = (slots: Slots, path: readonly string[], f: (s: Slots) => Slots): Slots => {
  if (path.length === 0) return f(slots);
  const [key, ...rest] = path;
  const item = slots[key];
  if (!isFolder(item)) return slots;
  const inner = updateSlotsAtPath(item.action.slots, rest, f);
  return inner === item.action.slots ? slots : { ...slots, [key]: { ...item, action: { ...item.action, slots: inner } } };
};

// Folder levels from this tile down: 0 for a tile, 1 for a folder without folders inside
export const folderHeight = (item: ButtonItem): number =>
  isFolder(item) ? 1 + Math.max(0, ...Object.values(item.action.slots).map(folderHeight)) : 0;

// Whether `item` fits into a container at `depth` (0 = a page grid or the vault)
export const fitsAtDepth = (item: ButtonItem, depth: number) => depth + folderHeight(item) <= MAX_FOLDER_DEPTH;

// Every tile below `slots`, folders and the tiles inside them included
export const allTiles = (slots: Slots): ButtonItem[] =>
  Object.values(slots).flatMap((item) => [item, ...(isFolder(item) ? allTiles(item.action.slots) : [])]);

// Tiles inside a folder, at any level
export const countInside = (item: ButtonItem) => (isFolder(item) ? allTiles(item.action.slots).length : 0);

// f applied to every tile, inside folders too (inner tiles first)
export const mapTilesDeep = (slots: Slots, f: (item: ButtonItem) => ButtonItem): Slots =>
  Object.fromEntries(
    Object.entries(slots).map(([k, item]) => [
      k,
      f(isFolder(item) ? { ...item, action: { ...item.action, slots: mapTilesDeep(item.action.slots, f) } } : item),
    ]),
  );

// A copy with fresh ids for the tile and everything inside, so two copies never share an id
// (the vault removes tiles by id)
export const cloneWithNewIds = (item: ButtonItem, newId: () => string): ButtonItem => {
  const copy = { ...structuredClone(item), id: newId() };
  return isFolder(copy)
    ? { ...copy, action: { ...copy.action, slots: mapTilesDeep(copy.action.slots, (t) => ({ ...t, id: newId() })) } }
    : copy;
};

export const withoutKey = (slots: Slots, key: string): Slots => {
  const next = { ...slots };
  delete next[key];
  return next;
};

// Lowest free slot number below `total`, or null when the grid is full
export const firstFreeSlot = (slots: Slots, total: number): number | null => {
  const free = Array.from({ length: total }, (_, i) => i).find((i) => !slots[String(i)]);
  return free ?? null;
};

export interface Location {
  pageIndex: number;
  path: string[];
}

// A vault entry by its place and id (ids may repeat in a hand-edited or older file)
export interface VaultRef {
  index: number;
  id: string;
}

export interface NamedLocation extends Location {
  // Page name, then the label of each folder on the path
  names: string[];
}

// Slots of the grid at `loc`, or null when the page or a folder on the path is gone
export const slotsAt = (pages: DeckPage[], loc: Location): Slots | null =>
  pages[loc.pageIndex] ? slotsAtPath(pages[loc.pageIndex].slots, loc.path) : null;

// `pages` with the grid at `loc` replaced by f(its slots)
export const updateSlotsAt = (pages: DeckPage[], loc: Location, f: (s: Slots) => Slots): DeckPage[] =>
  pages.map((p, i) => (i === loc.pageIndex ? { ...p, slots: updateSlotsAtPath(p.slots, loc.path, f) } : p));

// Page name, then the label of each folder down `path`
export const folderNames = (page: DeckPage, path: readonly string[], untitled: string): string[] => {
  const names = [page.name];
  let cur: Slots = page.slots;
  for (const key of path) {
    const item = cur[key];
    if (!isFolder(item)) break;
    names.push(item.label.trim() || untitled);
    cur = item.action.slots;
  }
  return names;
};

export const sameLocation = (a: Location, b: Location) =>
  a.pageIndex === b.pageIndex && a.path.length === b.path.length && a.path.every((k, i) => k === b.path[i]);

const keyOrder = (a: string, b: string) => Number(a) - Number(b) || a.localeCompare(b);

// Every page grid and every folder in it, pages in order, each folder right after its parent
export const listLocations = (pages: DeckPage[], untitled: string): NamedLocation[] => {
  const walk = (slots: Slots, loc: NamedLocation): NamedLocation[] => [
    loc,
    ...Object.keys(slots)
      .sort(keyOrder)
      .flatMap((key) => {
        const item = slots[key];
        return isFolder(item)
          ? walk(item.action.slots, {
              pageIndex: loc.pageIndex,
              path: [...loc.path, key],
              names: [...loc.names, item.label.trim() || untitled],
            })
          : [];
      }),
  ];
  return pages.flatMap((p, pageIndex) => walk(p.slots, { pageIndex, path: [], names: [p.name] }));
};

// Whether `loc` is the folder in slot `slotKey` of `source` or a folder inside it: where that tile
// may never go
const insideOwnTree = (loc: Location, source: Location, slotKey: string) =>
  loc.pageIndex === source.pageIndex && [...source.path, slotKey].every((k, i) => loc.path[i] === k);

// Where the tile at `source` (its container) / `slotKey` may be copied or moved: any other page
// grid or folder, except the tile's own folder tree, as long as the depth limit holds
export const transferTargets = (
  pages: DeckPage[],
  source: Location,
  slotKey: string,
  untitled: string,
): NamedLocation[] => {
  const item = slotsAt(pages, source)?.[slotKey];
  if (!item) return [];
  return listLocations(pages, untitled).filter(
    (loc) => !sameLocation(loc, source) && !insideOwnTree(loc, source, slotKey) && fitsAtDepth(item, loc.path.length),
  );
};

export type TransferResult =
  | { ok: true; pages: DeckPage[]; slot: number }
  | { ok: false; reason: "missing" | "full" | "depth" | "inside" };

// Copies or moves the tile at `source`/`slotKey` into the first free slot of `target`.
// A copy gets fresh ids (newId); a move keeps them.
export const transferTile = (
  pages: DeckPage[],
  source: Location,
  slotKey: string,
  target: Location,
  total: number,
  move: boolean,
  newId: () => string,
): TransferResult => {
  const item = slotsAt(pages, source)?.[slotKey];
  const targetSlots = slotsAt(pages, target);
  if (!item || !targetSlots) return { ok: false, reason: "missing" };
  if (insideOwnTree(target, source, slotKey)) return { ok: false, reason: "inside" };
  if (!fitsAtDepth(item, target.path.length)) return { ok: false, reason: "depth" };
  const slot = firstFreeSlot(targetSlots, total);
  if (slot === null) return { ok: false, reason: "full" };
  const placed = move ? item : cloneWithNewIds(item, newId);
  // Removing first is safe: the target is never inside the moved tile, so its path still holds
  const withoutSource = move ? updateSlotsAt(pages, source, (s) => withoutKey(s, slotKey)) : pages;
  return { ok: true, pages: updateSlotsAt(withoutSource, target, (s) => ({ ...s, [String(slot)]: placed })), slot };
};

// One entry off the vault: the one at `index` while it still holds `id`, else the first with that
// id. Ids should be unique, but a hand-edited or older file may repeat one; only this entry goes.
export const takeFromVault = (
  vault: ButtonItem[],
  index: number,
  id: string,
): { vault: ButtonItem[]; item: ButtonItem | null } => {
  const at = vault[index]?.id === id ? index : vault.findIndex((v) => v.id === id);
  return at < 0 ? { vault, item: null } : { vault: vault.filter((_, i) => i !== at), item: vault[at] };
};

// `item` in slot `slot` of the grid at `loc`; a tile already there moves to the end of the vault,
// and the vault entry it came from (`from`) leaves it. Null when the grid is gone or a folder
// would pass the depth limit there.
export const placeTile = (
  pages: DeckPage[],
  vault: ButtonItem[],
  loc: Location,
  slot: number,
  item: ButtonItem,
  from: VaultRef | null,
): { pages: DeckPage[]; vault: ButtonItem[]; displaced: ButtonItem | null } | null => {
  const slots = slotsAt(pages, loc);
  if (!slots || !fitsAtDepth(item, loc.path.length)) return null;
  const displaced = slots[String(slot)] ?? null;
  const rest = from ? takeFromVault(vault, from.index, from.id).vault : vault;
  return {
    pages: updateSlotsAt(pages, loc, (s) => ({ ...s, [String(slot)]: item })),
    vault: displaced ? [...rest, displaced] : rest,
    displaced,
  };
};

// Path into the folder in slot `slotKey` of the grid at `path`, or null from a grid at the limit
// (no folder can sit there)
export const pathInto = (path: readonly string[], slotKey: string): string[] | null =>
  path.length < MAX_FOLDER_DEPTH ? [...path, slotKey] : null;

// Page to show after page `deleted` of `count` goes while page `current` is open, or null when
// the open page keeps its index. Switching also leaves the open folder: when the open page itself
// goes, another page takes its index and the same slot keys could lead into one of its folders.
export const pageAfterDelete = (current: number, deleted: number, count: number): number | null =>
  deleted < current ? current - 1 : deleted === current ? Math.min(current, count - 2) : null;
