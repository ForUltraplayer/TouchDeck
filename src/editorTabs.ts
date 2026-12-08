/**
 * @file editorTabs.ts
 * @brief Layout of the button editor: which tabs a tile shows, the tab it opens on, keeping the
 *        open tab valid when the tile changes, and the action type cards (info tile kinds sit in
 *        the same grid). No React, so the node test runner loads it directly.
 */
import type { ButtonAction } from "./types";

// action: type and its fields, data: where a hardware tile's values come from,
// rows: the items a data tile shows, look: icon and colors, manage: copy, move, store, delete
export type EditorTab = "action" | "data" | "rows" | "look" | "manage";

// Info tile kinds offered as cards; a data tile shows as sys_stats, the hardware card
export type WidgetKindChoice = "clock" | "sys_stats" | "now_playing" | "stock";
type PlainType = Exclude<ButtonAction["type"], "widget" | "unsupported">;
export type ActionCard = PlainType | WidgetKindChoice;

export const CARD_GROUPS: { group: "run" | "control" | "deck" | "info"; cards: ActionCard[] }[] = [
  { group: "run", cards: ["app", "folder", "url"] },
  { group: "control", cards: ["volume", "media", "audio_device", "discord", "hotkey", "multi"] },
  { group: "deck", cards: ["page", "deck_folder"] },
  { group: "info", cards: ["clock", "sys_stats", "now_playing", "stock"] },
];

const WIDGET_CARDS: readonly string[] = CARD_GROUPS.find((g) => g.group === "info")!.cards;

export const isWidgetCard = (card: ActionCard): card is WidgetKindChoice => WIDGET_CARDS.includes(card);

// The card shown as picked; none for a tile from a newer version
export const cardOf = (action: ButtonAction): ActionCard | null =>
  action.type === "unsupported"
    ? null
    : action.type === "widget"
      ? action.kind === "data"
        ? "sys_stats"
        : action.kind
      : action.type;

// Hardware tiles (basic source or a data source) pick their source on the data tab; only a data
// tile has rows of its own. A new tile has nothing to copy, move or delete yet.
export const visibleTabs = (action: ButtonAction, existing: boolean): EditorTab[] => {
  const hardware = action.type === "widget" && (action.kind === "sys_stats" || action.kind === "data");
  const data = action.type === "widget" && action.kind === "data";
  return [
    "action",
    ...(hardware ? (["data"] as const) : []),
    ...(data ? (["rows"] as const) : []),
    "look",
    ...(existing ? (["manage"] as const) : []),
  ];
};

// An imported data tile still under review opens where its addresses are reviewed
export const initialTab = (action: ButtonAction): EditorTab =>
  action.type === "widget" && action.kind === "data" && (action.rows ?? []).length > 0 && action.confirmed !== true
    ? "data"
    : "action";

// A tab the tile no longer has (a basic source drops the rows tab) falls back to the action tab
export const clampTab = (tab: EditorTab, tabs: EditorTab[]): EditorTab => (tabs.includes(tab) ? tab : "action");
