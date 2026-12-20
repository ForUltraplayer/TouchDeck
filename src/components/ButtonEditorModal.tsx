import React, { useEffect, useId, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  AppWindow,
  Archive,
  ArrowRightCircle,
  Clock,
  Copy,
  Cpu,
  Folder,
  FolderOpen,
  Folders,
  Globe,
  Headphones,
  Image as ImageIcon,
  Info,
  Keyboard,
  Layers,
  MessageCircle,
  Music,
  Play,
  Plus,
  RotateCcw,
  Trash2,
  TrendingUp,
  Volume2,
  X,
  type LucideIcon,
} from "lucide-react";
import { api } from "../api";
import StockSymbolSearch, { FIXED_STOCK_SYMBOLS, isFixedMarket, MARKET_LABEL_KEYS } from "./StockSymbolSearch";
import { ColorPicker } from "./ColorPicker";
import { DataTileEditor } from "./DataTileEditor";
import {
  BASIC_SOURCE,
  DEFAULT_DATA_INTERVAL,
  DEFAULT_METRICS,
  dataSourceOf,
  MANUAL_SOURCE,
  rowsLostBySwitch,
  switchHardwareSource,
  type DataSourceDef,
} from "../dataTile";
import { countInside, MAX_FOLDER_DEPTH, type NamedLocation } from "../deckFolder";
import {
  CARD_GROUPS,
  cardOf,
  clampTab,
  initialTab,
  isWidgetCard,
  visibleTabs,
  type ActionCard,
  type EditorTab,
  type WidgetKindChoice,
} from "../editorTabs";
import { LANGUAGES, translate, useI18n, type TKey } from "../i18n";
import { DEFAULT_TITLE_COLOR, STATE_COLORS } from "../metricColor";
import type {
  AudioDeviceInfo,
  ButtonAction,
  ButtonItem,
  DeckPage,
  MultiStep,
  StockMarket,
} from "../types";

const TAB_KEYS: Record<EditorTab, TKey> = {
  action: "editor.tab.action",
  data: "editor.tab.data",
  rows: "editor.tab.rows",
  look: "editor.tab.look",
  manage: "editor.tab.manage",
};

const GROUP_KEYS: Record<(typeof CARD_GROUPS)[number]["group"], TKey> = {
  run: "card.group.run",
  control: "card.group.control",
  deck: "card.group.deck",
  info: "card.group.info",
};

// Short card names; the full type name (type.*) stays in the summary chip
const CARDS: Record<ActionCard, { key: TKey; full: TKey; Icon: LucideIcon }> = {
  app: { key: "card.app", full: "type.app", Icon: AppWindow },
  folder: { key: "card.folder", full: "type.folder", Icon: Folder },
  url: { key: "card.url", full: "type.url", Icon: Globe },
  volume: { key: "card.volume", full: "type.volume", Icon: Volume2 },
  media: { key: "card.media", full: "type.media", Icon: Play },
  audio_device: { key: "card.audioDevice", full: "type.audioDevice", Icon: Headphones },
  discord: { key: "card.discord", full: "type.discord", Icon: MessageCircle },
  hotkey: { key: "card.hotkey", full: "type.hotkey", Icon: Keyboard },
  multi: { key: "card.multi", full: "type.multi", Icon: Layers },
  page: { key: "card.page", full: "type.page", Icon: ArrowRightCircle },
  deck_folder: { key: "card.deckFolder", full: "type.deckFolder", Icon: Folders },
  clock: { key: "card.clock", full: "editor.widgetClock", Icon: Clock },
  sys_stats: { key: "card.sysStats", full: "editor.widgetSysStats", Icon: Cpu },
  now_playing: { key: "card.nowPlaying", full: "editor.widgetNowPlaying", Icon: Music },
  stock: { key: "card.stock", full: "editor.widgetStock", Icon: TrendingUp },
};

interface Props {
  slotIndex: number;
  initialItem?: ButtonItem;
  pages: DeckPage[];
  // Folder level of the grid this tile sits in (0 = the page grid)
  folderDepth: number;
  // Page grids and folders this tile may be copied or moved to (deckFolder.transferTargets)
  transferTargets: NamedLocation[];
  onSave: (slotIndex: number, item: ButtonItem) => void;
  // Saves the folder tile, then opens it on the deck
  onOpenFolder: (slotIndex: number, item: ButtonItem) => void;
  onDelete: (slotIndex: number) => void;
  // `edited`: unsaved changes made in the editor, saved with the move or copy
  onMoveToVault: (slotIndex: number, edited?: ButtonItem) => void;
  onTransfer: (slotIndex: number, target: NamedLocation, move: boolean, edited?: ButtonItem) => void;
  onClose: () => void;
  // The tile as the deck would draw it, with the values the deck already has (no requests of its own)
  renderPreview: (item: ButtonItem, iconAbsPath: string | undefined) => React.ReactNode;
}

const DEFAULT_NEW_ITEM = (label: string): ButtonItem => ({
  id: `btn-${Date.now()}`,
  label,
  showLabel: true,
  fontSize: 13,
  textColor: "#FFFFFF",
  bgColor: null,
  bgOpacity: null,
  iconPath: null,
  badge: null,
  accentColor: null,
  action: {
    type: "app",
    exe: "",
    args: "",
    workDir: "",
    procName: "",
    toggleMinimize: false,
  },
});

// A label still counts as untouched if it is the default of any language, so it survives a language switch
const isDefaultLabel = (label: string) =>
  LANGUAGES.some((l) => translate(l, "editor.newButton") === label);

function keyEventToTokens(e: React.KeyboardEvent): string[] | null {
  const ignore = ["Control", "Shift", "Alt", "Meta"];
  if (ignore.includes(e.key)) return null;

  const tokens: string[] = [];
  if (e.ctrlKey) tokens.push("Ctrl");
  if (e.shiftKey) tokens.push("Shift");
  if (e.altKey) tokens.push("Alt");
  if (e.metaKey) tokens.push("Win");

  let main = e.key;
  if (main === " ") main = "Space";
  else if (main === "Escape") main = "Esc";
  else if (main === "ArrowUp") main = "Up";
  else if (main === "ArrowDown") main = "Down";
  else if (main === "ArrowLeft") main = "Left";
  else if (main === "ArrowRight") main = "Right";
  else if (main.length === 1) main = main.toUpperCase();

  tokens.push(main);
  return tokens;
}

export const ButtonEditorModal: React.FC<Props> = ({
  slotIndex,
  initialItem,
  pages,
  folderDepth,
  transferTargets,
  onSave,
  onOpenFolder,
  onDelete,
  onMoveToVault,
  onTransfer,
  onClose,
  renderPreview,
}) => {
  const { t, language } = useI18n();
  const noWindowWaitHintId = useId();
  const [item, setItem] = useState<ButtonItem>(() =>
    initialItem ? structuredClone(initialItem) : DEFAULT_NEW_ITEM(t("editor.newButton"))
  );
  // Tracks whether the user explicitly picked a title/text color in this session so switching a
  // new or data tile onto basic hardware (sys_stats) defaults to grey ("") instead of "#FFFFFF".
  const [textColorTouched, setTextColorTouched] = useState(false);
  const [busy, setBusy] = useState(false);
  const [errorMsg, setErrorMsg] = useState("");
  const [recordingKey, setRecordingKey] = useState(false);
  const [audioDevices, setAudioDevices] = useState<AudioDeviceInfo[]>([]);
  const [transferIdx, setTransferIdx] = useState(0);
  const [tab, setTab] = useState<EditorTab>(() => (initialItem ? initialTab(initialItem.action) : "action"));
  // A new tile starts on the card grid; an existing one shows its card and its fields first
  const [cardsOpen, setCardsOpen] = useState(!initialItem);
  const tabs = visibleTabs(item.action, initialItem !== undefined);
  // A tab the tile no longer has (a basic source has no rows tab) shows the action tab instead
  const shownTab = clampTab(tab, tabs);
  // A picked icon is not in the deck's asset list until the tile is saved
  const [iconAbs, setIconAbs] = useState<string | undefined>(undefined);
  // Card picked while a folder still holds tiles, waiting for the user to accept losing them
  const [pendingType, setPendingType] = useState<ActionCard | null>(null);
  const tilesInFolder = countInside(item);
  // A new folder here would sit at folderDepth + 1
  const folderAllowed = item.action.type === "deck_folder" || folderDepth < MAX_FOLDER_DEPTH;
  const [hotkeyText, setHotkeyText] = useState(() =>
    initialItem?.action.type === "hotkey" ? initialItem.action.keys.join(" + ") : "Ctrl + Shift + M"
  );

  const [dataSources, setDataSources] = useState<DataSourceDef[]>([]);
  // Hardware tile: the data source picked on its card (until then, the one its rows came from),
  // and a source switch that would drop rows, waiting for a confirm
  const [dataMode, setDataMode] = useState<string | null>(null);
  const [pendingSource, setPendingSource] = useState<string | null>(null);
  // Card waiting for the user to accept that the data tile's rows go
  const [pendingKind, setPendingKind] = useState<ActionCard | null>(null);

  useEffect(() => {
    api.getDataSources().then(setDataSources).catch(() => {});
  }, []);

  useEffect(() => {
    if (!item.iconPath) {
      setIconAbs(undefined);
      return;
    }
    let live = true;
    api
      .resolveAsset(item.iconPath)
      .then((abs) => live && setIconAbs(abs))
      .catch(() => live && setIconAbs(undefined));
    return () => {
      live = false;
    };
  }, [item.iconPath]);

  // The hardware kind shows sys_stats (the basic source) and data tiles as one type.
  const widget = item.action.type === "widget" ? item.action : null;
  const hwSource =
    widget?.kind === "sys_stats"
      ? BASIC_SOURCE
      : widget?.kind === "data"
        ? (dataMode ?? dataSourceOf(widget.rows ?? [], dataSources[0]?.id ?? ""))
        : null;

  const isUntouchedWhite = (color: string) => !textColorTouched && color.trim().toUpperCase() === "#FFFFFF";

  const applyHardwareSource = (next: string) => {
    if (!widget) return;
    setPendingSource(null);
    if (next !== BASIC_SOURCE) setDataMode(next);
    setItem({
      ...item,
      textColor: next === BASIC_SOURCE && isUntouchedWhite(item.textColor) ? "" : item.textColor,
      action: switchHardwareSource(widget, next),
    });
  };

  const pickHardwareSource = (next: string) => {
    if (!widget || next === hwSource) return;
    if (rowsLostBySwitch(widget, next) > 0) setPendingSource(next);
    else applyHardwareSource(next);
  };

  const applyWidgetKind = (nextKind: WidgetKindChoice) => {
    if (!widget) return;
    setPendingSource(null);
    setPendingKind(null);
    const curMetrics = widget.metrics;
    const nextTextColor =
      nextKind === "sys_stats"
        ? isUntouchedWhite(item.textColor)
          ? ""
          : item.textColor
        : item.textColor || "#FFFFFF";
    setItem({
      ...item,
      textColor: nextTextColor,
      action: {
        type: "widget",
        kind: nextKind,
        metrics:
          nextKind === "sys_stats" ? (curMetrics && curMetrics.length > 0 ? curMetrics : DEFAULT_METRICS) : curMetrics,
        ...(nextKind === "stock" ? { market: widget.market ?? "krx", symbol: widget.symbol ?? "005930" } : {}),
      },
    });
  };

  const rowsHeld = widget?.kind === "data" ? (widget.rows ?? []).length : 0;

  useEffect(() => {
    if (item.action.type === "audio_device") {
      api.listAudioDevices().then(setAudioDevices).catch(() => {});
    }
  }, [item.action.type]);

  const applyCard = (card: ActionCard) => {
    setPendingType(null);
    setPendingKind(null);
    if (isWidgetCard(card) && widget) applyWidgetKind(card);
    else if (isWidgetCard(card)) setActionType("widget", card);
    else setActionType(card);
  };

  // The picked card does nothing (its fields stay). Leaving a folder that holds tiles drops them,
  // and leaving a data tile drops its rows, so both ask first.
  const pickCard = (card: ActionCard) => {
    if (card === cardOf(item.action)) return;
    setPendingSource(null);
    if (item.action.type === "deck_folder" && tilesInFolder > 0) setPendingType(card);
    else if (rowsHeld > 0) setPendingKind(card);
    else applyCard(card);
  };

  const setActionType = (type: ButtonAction["type"], kind: WidgetKindChoice = "clock") => {
    setPendingType(null);
    // Leaving sys_stats (where "" means grey) restores "#FFFFFF" for regular tiles; entering
    // sys_stats with untouched default "#FFFFFF" clears to "" so the title starts grey (#94A3B8).
    const baseTextColor =
      type === "widget" && kind === "sys_stats"
        ? isUntouchedWhite(item.textColor)
          ? ""
          : item.textColor
        : item.textColor || "#FFFFFF";
    const base = baseTextColor === item.textColor ? item : { ...item, textColor: baseTextColor };
    switch (type) {
      case "deck_folder":
        setItem({
          ...base,
          label: isDefaultLabel(base.label) ? t("folder.newName") : base.label,
          action: { type: "deck_folder", slots: {} },
        });
        break;
      case "app":
        setItem({
          ...base,
          action: {
            type: "app",
            exe: "",
            args: "",
            workDir: "",
            procName: "",
            toggleMinimize: false,
          },
        });
        break;
      case "folder":
        setItem({ ...base, action: { type: "folder", path: "" } });
        break;
      case "url":
        setItem({ ...base, action: { type: "url", url: "https://" } });
        break;
      case "volume":
        setItem({
          ...base,
          action: { type: "volume", command: "up", step: 5, target: "speaker" },
        });
        break;
      case "media":
        setItem({ ...base, action: { type: "media", command: "play_pause" } });
        break;
      case "audio_device":
        setItem({ ...base, action: { type: "audio_device", deviceId: null } });
        break;
      case "hotkey":
        setItem({
          ...base,
          action: {
            type: "hotkey",
            keys: hotkeyText
              .split("+")
              .map((s) => s.trim())
              .filter(Boolean),
          },
        });
        break;
      case "multi":
        setItem({
          ...base,
          action: {
            type: "multi",
            steps: [{ action: { type: "url", url: "https://" }, delayMs: 200 }],
          },
        });
        break;
      case "page":
        setItem({ ...base, action: { type: "page", pageIndex: 0 } });
        break;
      case "discord":
        setItem({ ...base, action: { type: "discord", command: "mute" } });
        break;
      case "widget":
        setItem({
          ...base,
          action: {
            type: "widget",
            kind,
            metrics: DEFAULT_METRICS,
            ...(kind === "stock" ? { market: "krx" as const, symbol: "005930" } : {}),
          },
        });
        break;
    }
  };

  const handleBrowseApp = async () => {
    try {
      const selected = await openDialog({
        multiple: false,
        filters: [{ name: t("editor.filterApp"), extensions: ["lnk", "exe", "cmd", "bat", "vbs", "url"] }],
      });
      if (!selected || typeof selected !== "string") return;
      setBusy(true);
      const resolved = await api.inspectDrop(selected);
      if (resolved.kind === "url") {
        setItem((prev) => ({
          ...prev,
          label: isDefaultLabel(prev.label) ? resolved.label : prev.label,
          iconPath: resolved.iconPath ?? prev.iconPath,
          action: { type: "url", url: resolved.url },
        }));
      } else if (resolved.kind === "folder") {
        setItem((prev) => ({
          ...prev,
          label: isDefaultLabel(prev.label) ? resolved.label : prev.label,
          iconPath: resolved.iconPath ?? prev.iconPath,
          action: { type: "folder", path: resolved.exe },
        }));
      } else {
        setItem((prev) => ({
          ...prev,
          label: isDefaultLabel(prev.label) ? resolved.label : prev.label,
          iconPath: resolved.iconPath ?? prev.iconPath,
          action: {
            type: "app",
            exe: resolved.exe,
            args: resolved.args,
            workDir: resolved.workDir,
            procName: resolved.procName,
            toggleMinimize: false,
            ...(prev.action.type === "app" && prev.action.noWindowWait ? { noWindowWait: true } : {}),
          },
        }));
      }
      setErrorMsg("");
    } catch (e) {
      setErrorMsg(t("editor.fileReadFailed", { error: String(e) }));
    } finally {
      setBusy(false);
    }
  };

  const handleBrowseFolder = async () => {
    try {
      const selected = await openDialog({ directory: true, multiple: false });
      if (!selected || typeof selected !== "string") return;
      setBusy(true);
      const resolved = await api.inspectDrop(selected);
      setItem((prev) => ({
        ...prev,
        label: isDefaultLabel(prev.label) ? resolved.label : prev.label,
        iconPath: resolved.iconPath ?? prev.iconPath,
        action: { type: "folder", path: selected },
      }));
      setErrorMsg("");
    } catch (e) {
      setErrorMsg(t("editor.folderReadFailed", { error: String(e) }));
    } finally {
      setBusy(false);
    }
  };

  const handleFetchFavicon = async () => {
    if (item.action.type !== "url") return;
    setBusy(true);
    try {
      const rel = await api.fetchFavicon(item.action.url);
      setItem((prev) => ({ ...prev, iconPath: rel }));
    } catch {
      // keep existing icon
    } finally {
      setBusy(false);
    }
  };

  const handleBrowseIcon = async () => {
    try {
      const selected = await openDialog({
        multiple: false,
        filters: [{ name: t("editor.filterImage"), extensions: ["png", "jpg", "jpeg", "webp", "ico", "svg"] }],
      });
      if (!selected || typeof selected !== "string") return;
      setBusy(true);
      const rel = await api.importImage(selected, "icon");
      setItem((prev) => ({ ...prev, iconPath: rel }));
      setErrorMsg("");
    } catch (e) {
      setErrorMsg(t("editor.iconImportFailed", { error: String(e) }));
    } finally {
      setBusy(false);
    }
  };

  // The tile as it is saved: the typed hotkey text becomes keys, blank keys of multi steps go
  const finalItem = (): ButtonItem => {
    if (item.action.type === "hotkey") {
      return {
        ...item,
        action: {
          type: "hotkey",
          keys: hotkeyText
            .split("+")
            .map((s) => s.trim())
            .filter(Boolean),
        },
      };
    }
    if (item.action.type === "multi") {
      return {
        ...item,
        action: {
          type: "multi",
          steps: item.action.steps.map((st) =>
            st.action.type === "hotkey"
              ? {
                  ...st,
                  action: {
                    type: "hotkey",
                    keys: st.action.keys.map((k) => k.trim()).filter(Boolean),
                  },
                }
              : st
          ),
        },
      };
    }
    return item;
  };

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    onSave(slotIndex, finalItem());
  };

  // Changes not saved yet go with a copy, move or vault from the manage tab instead of being lost
  const saved = finalItem();
  const unsaved = initialItem && JSON.stringify(saved) !== JSON.stringify(initialItem) ? saved : undefined;
  // A press that starts on the backdrop and ends there closes the editor. One that only closes an
  // open popover (a click outside it) does not, nor a drag that ends outside the card.
  const backdropPress = useRef(false);

  const useCustomBg = item.bgColor !== null || item.bgOpacity !== null;
  const pickedCard = cardOf(item.action);
  // Same test as the opening tab: an imported data tile whose addresses are not allowed yet
  const needsReview = widget !== null && initialTab(item.action) === "data";
  const hwSourceName =
    hwSource === BASIC_SOURCE
      ? t("editor.chipBasic")
      : hwSource === MANUAL_SOURCE
        ? t("editor.chipManual")
        : (dataSources.find((s) => s.id === hwSource)?.shortName ?? hwSource);
  const typeName =
    pickedCard === null
      ? t("type.unsupported")
      : isWidgetCard(pickedCard)
        ? `${t("card.group.info")} · ${t(CARDS[pickedCard].key)}`
        : t(CARDS[pickedCard].full);
  // [key, text]: the type first, then what else sums the tile up
  const summaryChips: [string, string][] = [
    ["type", typeName],
    ...(item.action.type === "app" && item.action.noWindowWait
      ? [["noWindowWait", t("editor.chipNoWindowWait")] as [string, string]]
      : []),
    ...(hwSourceName ? [["source", hwSourceName] as [string, string]] : []),
    ...(widget?.kind === "data"
      ? ([
          ["rows", t("editor.chipRows", { n: rowsHeld })],
          ["interval", t("data.seconds", { n: ((widget.intervalMs ?? DEFAULT_DATA_INTERVAL) / 1000).toLocaleString(language) })],
        ] as [string, string][])
      : []),
    ...(widget?.kind === "stock" && widget.symbol ? [["symbol", widget.symbol] as [string, string]] : []),
    ...(item.action.type === "deck_folder" ? [["tiles", t("editor.chipTiles", { n: tilesInFolder })] as [string, string]] : []),
    ...(item.badge ? [["badge", t("editor.chipBadge", { badge: item.badge })] as [string, string]] : []),
  ];

  return (
    <div
      className="modal-backdrop"
      onPointerDown={(e) => {
        backdropPress.current = e.target === e.currentTarget && !document.querySelector(":popover-open");
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget && backdropPress.current) onClose();
        backdropPress.current = false;
      }}
    >
      <form
        className="modal-card editor-card"
        onClick={(e) => e.stopPropagation()}
        onSubmit={handleSubmit}
      >
        <div className="modal-header">
          <span>{t("editor.title", { n: slotIndex + 1 })}</span>
          <button type="button" className="icon-btn" onClick={onClose}>
            <X size={16} />
          </button>
        </div>

        <div className="editor-top">
          {/* Drawn by the deck's own tile, but never pressed: inert, no slot index */}
          <div className="editor-preview" inert>
            {renderPreview(item, iconAbs)}
          </div>
          <div className="editor-top-main">
            <div className="inline-group">
              <input
                type="text"
                value={item.label}
                aria-label={t("editor.label")}
                onChange={(e) => setItem({ ...item, label: e.target.value })}
                placeholder={t("editor.labelPlaceholder")}
              />
              <label className="check-pill">
                <input
                  type="checkbox"
                  checked={item.showLabel}
                  onChange={(e) => setItem({ ...item, showLabel: e.target.checked })}
                />
                {t("editor.showLabel")}
              </label>
            </div>
            <div className="editor-chips">
              {summaryChips.map(([key, chip]) => (
                <span key={key} className={`editor-chip ${key === "type" ? "editor-chip-type" : ""}`}>
                  {chip}
                </span>
              ))}
            </div>
          </div>
        </div>

        <div className="editor-tabs" role="tablist">
          {tabs.map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={shownTab === id}
              className={`editor-tab ${shownTab === id ? "editor-tab-on" : ""}`}
              onClick={() => setTab(id)}
            >
              {t(TAB_KEYS[id])}
              {id === "rows" && rowsHeld > 0 && <span className="editor-tab-badge">{rowsHeld}</span>}
              {id === "data" && needsReview && <span className="editor-tab-badge editor-tab-warn">!</span>}
            </button>
          ))}
        </div>

        <div className="modal-body">
          {shownTab === "action" && (
            <>
              {!cardsOpen && (
                <div className="field-row">
                  <label>{t("editor.actionType")}</label>
                  <div className="inline-group">
                    <span className="action-current">
                      {pickedCard && React.createElement(CARDS[pickedCard].Icon, { size: 15, strokeWidth: 1.8 })}
                      <span>{typeName}</span>
                    </span>
                    {/* A tile from a newer version keeps its action: changing it would drop it */}
                    <button
                      type="button"
                      className="btn-secondary"
                      disabled={item.action.type === "unsupported"}
                      onClick={() => setCardsOpen(true)}
                    >
                      {t("editor.changeType")}
                    </button>
                  </div>
                </div>
              )}
              {/* A tile from a newer version keeps its action: every card is off, changing it would drop it */}
              {cardsOpen && (
                <div className="action-cards" role="radiogroup" aria-label={t("editor.actionType")}>
                  {CARD_GROUPS.map(({ group, cards }) => (
                    <React.Fragment key={group}>
                      <div className="action-card-group">{t(GROUP_KEYS[group])}</div>
                      {cards.map((card) => {
                        const { key, Icon } = CARDS[card];
                        const on = card === pickedCard;
                        return (
                          <button
                            key={card}
                            type="button"
                            role="radio"
                            aria-checked={on}
                            className={`action-card ${on ? "action-card-on" : ""}`}
                            disabled={item.action.type === "unsupported" || (card === "deck_folder" && !folderAllowed)}
                            // The limit is never shown as a number: the tooltip and the line under the group say why
                            title={card === "deck_folder" && !folderAllowed ? t("folder.depthLimit") : undefined}
                            onClick={() => pickCard(card)}
                          >
                            <Icon size={15} strokeWidth={1.8} />
                            <span>{t(key)}</span>
                          </button>
                        );
                      })}
                      {/* Right under the card that is off, shown rather than a tooltip only (a touch
                          screen has no hover). Never a number. */}
                      {!folderAllowed && cards.includes("deck_folder") && (
                        <div className="action-card-note">{t("folder.depthLimit")}</div>
                      )}
                    </React.Fragment>
                  ))}
                </div>
              )}
              {pendingType && (
                <div className="data-switch-confirm">
                  <span>{t("folder.typeLoses", { n: tilesInFolder })}</span>
                  <div className="inline-group">
                    <button type="button" className="btn-secondary" onClick={() => setPendingType(null)}>
                      {t("common.cancel")}
                    </button>
                    <button type="button" className="btn-danger" onClick={() => applyCard(pendingType)}>
                      {t("data.switchConfirm")}
                    </button>
                  </div>
                </div>
              )}
              {pendingKind && (
                <div className="data-switch-confirm">
                  <span>{t("data.kindLoses", { n: rowsHeld })}</span>
                  <div className="inline-group">
                    <button type="button" className="btn-secondary" onClick={() => setPendingKind(null)}>
                      {t("common.cancel")}
                    </button>
                    <button type="button" className="btn-danger" onClick={() => applyCard(pendingKind)}>
                      {t("data.switchConfirm")}
                    </button>
                  </div>
                </div>
              )}

              {item.action.type === "deck_folder" && (
                <div className="field-row">
                  <label>{t("folder.contents")}</label>
                  <div className="inline-group">
                    <span className="field-hint">
                      {t("folder.summary", { n: tilesInFolder })}
                    </span>
                    <button type="button" className="btn-secondary" onClick={() => onOpenFolder(slotIndex, item)}>
                      <Folders size={13} /> {t("folder.open")}
                    </button>
                  </div>
                </div>
              )}

              {item.action.type === "unsupported" && (
                <div className="editor-unsupported">
                  {t("editor.unsupported", { type: String(item.action.raw.type ?? "?") })}
                </div>
              )}

              {item.action.type === "app" && (() => {
                const appAction = item.action;
                const noWindowWait = appAction.noWindowWait ?? false;
                return (
                  <>
                    <div className="field-row">
                      <label>{t("editor.exe")}</label>
                      <div className="inline-group">
                        <input
                          type="text"
                          value={appAction.exe}
                          onChange={(e) =>
                            setItem({
                              ...item,
                              action: { ...appAction, type: "app", exe: e.target.value },
                            })
                          }
                          placeholder={t("editor.exePlaceholder")}
                        />
                        <button type="button" className="btn-secondary" onClick={handleBrowseApp} disabled={busy}>
                          <FolderOpen size={14} /> {t("editor.browse")}
                        </button>
                      </div>
                    </div>
                    <div className="field-row two-col">
                      <div>
                        <label>{t("editor.args")}</label>
                        <input
                          type="text"
                          value={appAction.args ?? ""}
                          onChange={(e) =>
                            setItem({
                              ...item,
                              action: { ...appAction, args: e.target.value },
                            })
                          }
                          placeholder={t("editor.argsPlaceholder")}
                        />
                      </div>
                      <div>
                        <label>{t("editor.procName")}</label>
                        <input
                          type="text"
                          value={appAction.procName ?? ""}
                          disabled={noWindowWait}
                          onChange={(e) =>
                            setItem({
                              ...item,
                              action: { ...appAction, procName: e.target.value },
                            })
                          }
                          placeholder={t("editor.procPlaceholder")}
                        />
                      </div>
                    </div>
                    <label className="check-pill">
                      <input
                        type="checkbox"
                        checked={appAction.toggleMinimize ?? false}
                        disabled={noWindowWait}
                        onChange={(e) =>
                          setItem({
                            ...item,
                            action: { ...appAction, toggleMinimize: e.target.checked },
                          })
                        }
                      />
                      {t("editor.toggleMinimize")}
                    </label>
                    <div className="check-option">
                      <label className="check-pill">
                        <input
                          type="checkbox"
                          checked={noWindowWait}
                          aria-describedby={noWindowWaitHintId}
                          onChange={(e) => {
                            const { noWindowWait: _prev, ...rest } = appAction;
                            setItem({
                              ...item,
                              action: e.target.checked ? { ...rest, noWindowWait: true } : rest,
                            });
                          }}
                        />
                        {t("editor.noWindowWait")}
                      </label>
                      <span id={noWindowWaitHintId} className="field-hint">
                        {t("editor.noWindowWaitHint")}
                      </span>
                    </div>
                  </>
                );
              })()}

              {item.action.type === "folder" && (
                <div className="field-row">
                  <label>{t("editor.folderPath")}</label>
                  <div className="inline-group">
                    <input
                      type="text"
                      value={item.action.path}
                      onChange={(e) =>
                        setItem({ ...item, action: { type: "folder", path: e.target.value } })
                      }
                      placeholder="X:\work"
                    />
                    <button type="button" className="btn-secondary" onClick={handleBrowseFolder} disabled={busy}>
                      <FolderOpen size={14} /> {t("editor.browse")}
                    </button>
                  </div>
                </div>
              )}

              {item.action.type === "url" && (
                <div className="field-row">
                  <label>{t("editor.url")}</label>
                  <div className="inline-group">
                    <input
                      type="text"
                      value={item.action.url}
                      onChange={(e) =>
                        setItem({ ...item, action: { type: "url", url: e.target.value } })
                      }
                      placeholder="https://..."
                    />
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={handleFetchFavicon}
                      disabled={busy}
                      title={t("editor.faviconTitle")}
                    >
                      <Globe size={14} /> {t("editor.favicon")}
                    </button>
                  </div>
                </div>
              )}

              {item.action.type === "volume" && (
                <div className="field-row two-col">
                  <div>
                    <label>{t("editor.volTarget")}</label>
                    <select
                      value={
                        item.action.target === "mic"
                          ? "mic_mute"
                          : item.action.command
                      }
                      onChange={(e) => {
                        const v = e.target.value;
                        if (v === "mic_mute") {
                          setItem({
                            ...item,
                            action: { type: "volume", command: "mute", step: 0, target: "mic" },
                          });
                        } else {
                          setItem({
                            ...item,
                            action: {
                              type: "volume",
                              command: v as "up" | "down" | "mute",
                              step: (item.action as Extract<ButtonAction, { type: "volume" }>).step || 5,
                              target: "speaker",
                            },
                          });
                        }
                      }}
                    >
                      <option value="up">{t("editor.volUp")}</option>
                      <option value="down">{t("editor.volDown")}</option>
                      <option value="mute">{t("editor.volMute")}</option>
                      <option value="mic_mute">{t("editor.micMute")}</option>
                    </select>
                  </div>
                  {item.action.target !== "mic" && item.action.command !== "mute" && (
                    <div>
                      <label>{t("editor.volStep")}</label>
                      <input
                        type="number"
                        min={1}
                        max={25}
                        value={item.action.step}
                        onChange={(e) =>
                          setItem({
                            ...item,
                            action: {
                              type: "volume",
                              command: (item.action as Extract<ButtonAction, { type: "volume" }>).command,
                              step: Math.min(25, Math.max(1, Math.round(Number(e.target.value)) || 5)),
                              target: "speaker",
                            },
                          })
                        }
                      />
                    </div>
                  )}
                </div>
              )}

              {item.action.type === "media" && (
                <div className="field-row">
                  <label>{t("editor.mediaCommand")}</label>
                  <select
                    value={item.action.command}
                    onChange={(e) =>
                      setItem({
                        ...item,
                        action: {
                          type: "media",
                          command: e.target.value as "play_pause" | "next" | "prev" | "stop",
                        },
                      })
                    }
                  >
                    <option value="play_pause">{t("media.playPause")}</option>
                    <option value="next">{t("media.next")}</option>
                    <option value="prev">{t("media.prev")}</option>
                    <option value="stop">{t("media.stop")}</option>
                  </select>
                </div>
              )}

              {item.action.type === "audio_device" && (
                <div className="field-row">
                  <label>{t("editor.audioDevice")}</label>
                  <select
                    value={item.action.deviceId ?? ""}
                    onChange={(e) =>
                      setItem({
                        ...item,
                        action: {
                          type: "audio_device",
                          deviceId: e.target.value ? e.target.value : null,
                        },
                      })
                    }
                  >
                    <option value="">{t("editor.audioCycle")}</option>
                    {audioDevices.map((d) => (
                      <option key={d.id} value={d.id}>
                        {d.name} {d.isDefault ? t("editor.audioDefault") : ""}
                      </option>
                    ))}
                  </select>
                </div>
              )}

              {item.action.type === "discord" && (
                <div className="field-row">
                  <label>{t("editor.discordCommand")}</label>
                  <select
                    value={item.action.command}
                    onChange={(e) =>
                      setItem({
                        ...item,
                        action: {
                          type: "discord",
                          command: e.target.value as "mute" | "deaf" | "disconnect",
                        },
                      })
                    }
                  >
                    <option value="mute">{t("editor.micMute")}</option>
                    <option value="deaf">{t("editor.discordDeaf")}</option>
                    <option value="disconnect">{t("editor.discordDisconnect")}</option>
                  </select>
                </div>
              )}

              {item.action.type === "hotkey" && (
                <div className="field-row">
                  <label>{t("type.hotkey")}</label>
                  <div className="inline-group">
                    <input
                      type="text"
                      value={recordingKey ? t("editor.hotkeyPrompt") : hotkeyText}
                      readOnly={recordingKey}
                      onChange={(e) => setHotkeyText(e.target.value)}
                      onKeyDown={(e) => {
                        if (!recordingKey) return;
                        e.preventDefault();
                        e.stopPropagation();
                        const tokens = keyEventToTokens(e);
                        if (tokens) {
                          setHotkeyText(tokens.join(" + "));
                          setRecordingKey(false);
                        }
                      }}
                      placeholder="Ctrl + Shift + M"
                    />
                    <button
                      type="button"
                      className={recordingKey ? "btn-primary" : "btn-secondary"}
                      onClick={() => setRecordingKey((v) => !v)}
                    >
                      {t(recordingKey ? "editor.hotkeyWaiting" : "editor.hotkeyRecord")}
                    </button>
                  </div>
                </div>
              )}

              {item.action.type === "multi" && (
                <div className="field-row">
                  <div className="section-title-row">
                    <label>{t("editor.steps", { count: item.action.steps.length })}</label>
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => {
                        const cur = (item.action as Extract<ButtonAction, { type: "multi" }>).steps;
                        const next: MultiStep[] = [
                          ...cur,
                          { action: { type: "app", exe: "", args: "", workDir: "", procName: "" }, delayMs: 200 },
                        ];
                        setItem({ ...item, action: { type: "multi", steps: next } });
                      }}
                    >
                      <Plus size={13} /> {t("editor.addStep")}
                    </button>
                  </div>
                  <div className="multi-list">
                    {item.action.steps.map((st, sIdx) => (
                      <div key={sIdx} className="multi-row">
                        <select
                          value={st.action.type}
                          onChange={(e) => {
                            const stepType = e.target.value as ButtonAction["type"];
                            const cur = [...(item.action as Extract<ButtonAction, { type: "multi" }>).steps];
                            const newAct: ButtonAction =
                              stepType === "folder"
                                ? { type: "folder", path: "" }
                                : stepType === "url"
                                ? { type: "url", url: "https://" }
                                : stepType === "hotkey"
                                ? { type: "hotkey", keys: ["Ctrl", "C"] }
                                : stepType === "media"
                                ? { type: "media", command: "play_pause" }
                                : { type: "app", exe: "", args: "", workDir: "", procName: "" };
                            cur[sIdx] = { ...cur[sIdx], action: newAct };
                            setItem({ ...item, action: { type: "multi", steps: cur } });
                          }}
                        >
                          <option value="app">{t("editor.stepApp")}</option>
                          <option value="folder">{t("editor.stepFolder")}</option>
                          <option value="url">URL</option>
                          <option value="media">{t("editor.stepMedia")}</option>
                          <option value="hotkey">{t("editor.stepHotkey")}</option>
                        </select>
                        <input
                          type="text"
                          value={
                            st.action.type === "app"
                              ? st.action.exe
                              : st.action.type === "folder"
                              ? st.action.path
                              : st.action.type === "url"
                              ? st.action.url
                              : st.action.type === "hotkey"
                              ? st.action.keys.join("+")
                              : st.action.type === "media"
                              ? st.action.command
                              : ""
                          }
                          onChange={(e) => {
                            const v = e.target.value;
                            const cur = [...(item.action as Extract<ButtonAction, { type: "multi" }>).steps];
                            const a = cur[sIdx].action;
                            if (a.type === "app") cur[sIdx].action = { ...a, exe: v };
                            else if (a.type === "folder") cur[sIdx].action = { type: "folder", path: v };
                            else if (a.type === "url") cur[sIdx].action = { type: "url", url: v };
                            else if (a.type === "hotkey")
                              cur[sIdx].action = {
                                type: "hotkey",
                                keys: v.split("+").map((k) => k.trim()),
                              };
                            else if (a.type === "media")
                              cur[sIdx].action = { type: "media", command: v as "play_pause" | "next" | "prev" | "stop" };
                            setItem({ ...item, action: { type: "multi", steps: cur } });
                          }}
                          placeholder={t("editor.stepPlaceholder")}
                        />
                        <input
                          type="number"
                          style={{ width: 68 }}
                          min={0}
                          max={10000}
                          step={100}
                          value={st.delayMs}
                          onChange={(e) => {
                            const cur = [...(item.action as Extract<ButtonAction, { type: "multi" }>).steps];
                            cur[sIdx] = {
                              ...cur[sIdx],
                              delayMs: Math.min(10000, Math.max(0, Math.round(Number(e.target.value)) || 0)),
                            };
                            setItem({ ...item, action: { type: "multi", steps: cur } });
                          }}
                          title={t("editor.stepDelay")}
                        />
                        <button
                          type="button"
                          className="icon-btn"
                          onClick={() => {
                            const cur = (item.action as Extract<ButtonAction, { type: "multi" }>).steps.filter(
                              (_, i) => i !== sIdx
                            );
                            setItem({ ...item, action: { type: "multi", steps: cur } });
                          }}
                        >
                          <Trash2 size={13} />
                        </button>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {item.action.type === "page" && (
                <div className="field-row">
                  <label>{t("editor.targetPage")}</label>
                  <select
                    value={item.action.pageIndex}
                    onChange={(e) =>
                      setItem({
                        ...item,
                        action: { type: "page", pageIndex: Number(e.target.value) },
                      })
                    }
                  >
                    {pages.map((p, idx) => (
                      <option key={p.id} value={idx}>
                        {idx + 1}. {p.name}
                      </option>
                    ))}
                  </select>
                </div>
              )}

              {item.action.type === "widget" && (
                <>
                  {item.action.kind === "stock" && (() => {
                    const act = item.action;
                    const market = act.market ?? "krx";
                    const fixedChoices = FIXED_STOCK_SYMBOLS.filter((f) => f.market === market);
                    return (
                      <>
                        <StockSymbolSearch
                          onPick={(nextMarket, symbol) =>
                            setItem({ ...item, action: { ...act, market: nextMarket, symbol } })
                          }
                        />
                        <div className="field-row two-col">
                          <div>
                            <label>{t("editor.stockMarket")}</label>
                            <select
                              value={market}
                              onChange={(e) => {
                                const nextMarket = e.target.value as StockMarket;
                                // Index, futures and exchange-rate markets only take their listed
                                // symbols; a stock code does not carry over between the two kinds.
                                const choices = FIXED_STOCK_SYMBOLS.filter((f) => f.market === nextMarket);
                                const symbol =
                                  choices.length > 0
                                    ? choices.some((f) => f.symbol === act.symbol)
                                      ? act.symbol
                                      : choices[0].symbol
                                    : isFixedMarket(market)
                                      ? ""
                                      : act.symbol;
                                setItem({ ...item, action: { ...act, market: nextMarket, symbol } });
                              }}
                            >
                              {(Object.keys(MARKET_LABEL_KEYS) as StockMarket[]).map((m) => (
                                <option key={m} value={m}>
                                  {t(MARKET_LABEL_KEYS[m])}
                                </option>
                              ))}
                            </select>
                          </div>
                          <div>
                            <label>{t("editor.stockSymbol")}</label>
                            {fixedChoices.length > 0 ? (
                              <select
                                value={act.symbol ?? ""}
                                onChange={(e) =>
                                  setItem({ ...item, action: { ...act, symbol: e.target.value } })
                                }
                              >
                                {fixedChoices.map((f) => (
                                  <option key={f.symbol} value={f.symbol}>
                                    {t(f.labelKey)}
                                  </option>
                                ))}
                              </select>
                            ) : (
                              <input
                                type="text"
                                value={act.symbol ?? ""}
                                placeholder={market === "krx" ? "005930" : "AAPL"}
                                onChange={(e) =>
                                  setItem({
                                    ...item,
                                    action: { ...act, symbol: e.target.value.toUpperCase() },
                                  })
                                }
                              />
                            )}
                          </div>
                        </div>
                        <div className="hint-text">{t("editor.stockHint")}</div>
                      </>
                    );
                  })()}
                </>
              )}
              {/* Where the rest lives: one line per other tab this tile has */}
              <div className="editor-guide">
                <Info size={14} />
                <div>
                  {(["data", "rows", "look", "manage"] as const)
                    .filter((id) => tabs.includes(id))
                    .map((id) => (
                      <p key={id}>{t(`editor.guide.${id}`)}</p>
                    ))}
                </div>
              </div>
            </>
          )}

          {shownTab === "data" && widget && item.action.type === "widget" && (
            <>
              {hwSource !== null && (
                <div className="field-row">
                  <label>{t("data.sources")}</label>
                  <div className="data-cards">
                    {[
                      { id: BASIC_SOURCE, name: t("data.sourceBasic") },
                      ...dataSources.map((s) => ({ id: s.id, name: s.shortName ?? s.name })),
                      { id: MANUAL_SOURCE, name: t("data.manual") },
                    ].map((c) => (
                      <button
                        key={c.id}
                        type="button"
                        className={`data-card ${hwSource === c.id ? "data-card-active" : ""}`}
                        aria-pressed={hwSource === c.id}
                        onClick={() => pickHardwareSource(c.id)}
                      >
                        <span className="data-card-name">{c.name}</span>
                      </button>
                    ))}
                  </div>
                  {pendingSource && (
                    <div className="data-switch-confirm">
                      <span>{t("data.switchLoses", { n: rowsLostBySwitch(widget, pendingSource) })}</span>
                      <div className="inline-group">
                        <button type="button" className="btn-secondary" onClick={() => setPendingSource(null)}>
                          {t("common.cancel")}
                        </button>
                        <button type="button" className="btn-danger" onClick={() => applyHardwareSource(pendingSource)}>
                          {t("data.switchConfirm")}
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              )}
              {item.action.kind === "sys_stats" && (() => {
                const selected =
                  item.action.metrics && item.action.metrics.length > 0
                    ? item.action.metrics
                    : DEFAULT_METRICS;
                // CPU temperature moved to data tiles in 0.3.6: offered only to clear an old selection.
                const opts = ([
                  ["cpu_pct", "metric.cpuPct"],
                  ["cpu_clk", "metric.cpuClk"],
                  ["cpu_temp", "metric.cpuTemp"],
                  ["ram_pct", "metric.ramPct"],
                  ["gpu_pct", "metric.gpuPct"],
                  ["gpu_temp", "metric.gpuTemp"],
                  ["gpu_clk", "metric.gpuClk"],
                  ["vram_pct", "metric.vramPct"],
                ] as [string, TKey][]).filter(([key]) => key !== "cpu_temp" || selected.includes(key));
                return (
                  <div className="field-row">
                    <label>{t("editor.metrics")}</label>
                    <div className="metric-grid">
                      {opts.map(([key, labelKey]) => {
                        const checked = selected.includes(key);
                        return (
                          <label key={key} className="check-pill">
                            <input
                              type="checkbox"
                              checked={checked}
                              disabled={!checked && selected.length >= 4}
                              onChange={(e) => {
                                const next = e.target.checked
                                  ? [...selected, key]
                                  : selected.filter((k) => k !== key);
                                setItem({
                                  ...item,
                                  action: { ...widget, metrics: next.length > 0 ? next : ["cpu_pct"] },
                                });
                              }}
                            />
                            {t(labelKey)}
                          </label>
                        );
                      })}
                    </div>
                    {selected.includes("cpu_temp") && (
                      <div className="hint-text">
                        {t("editor.cpuTempHint")}
                      </div>
                    )}
                  </div>
                );
              })()}
            </>
          )}
          {/* Mounted on every tab: its connection check, login and review state outlive a tab switch */}
          {item.action.type === "widget" && item.action.kind === "data" && (
            <DataTileEditor
              action={item.action}
              onChange={(action) => setItem({ ...item, action })}
              sources={dataSources}
              mode={hwSource ?? ""}
              tab={shownTab}
            />
          )}

          {shownTab === "look" && (
            <>

              <div className="field-row">
                <label>{t("editor.icon")}</label>
                <div className="inline-group">
                  <button type="button" className="btn-secondary" onClick={handleBrowseIcon} disabled={busy}>
                    <ImageIcon size={14} /> {t("common.pickImage")}
                  </button>
                  {item.iconPath && (
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => setItem({ ...item, iconPath: null })}
                    >
                      <RotateCcw size={14} /> {t("editor.defaultIcon")}
                    </button>
                  )}
                  <span className="hint-text">
                    {t(item.iconPath ? "editor.iconApplied" : "editor.iconDefault")}
                  </span>
                </div>
              </div>

              <div className="field-row two-col">
                <div>
                  <label>{t("editor.badge")}</label>
                  <input
                    type="text"
                    maxLength={8}
                    value={item.badge ?? ""}
                    onChange={(e) =>
                      setItem({ ...item, badge: e.target.value ? e.target.value : null })
                    }
                    placeholder={t("editor.badgePlaceholder")}
                  />
                </div>
                <div>
                  <label>{t("editor.accent")}</label>
                  <ColorPicker
                    value={item.accentColor}
                    defaultSwatch={{ color: null, title: t("editor.accentClear") }}
                    onChange={(c) => setItem({ ...item, accentColor: c })}
                  />
                </div>
              </div>

              <div className="field-row two-col">
                <div>
                  <label>{t("editor.fontSize")}</label>
                  <input
                    type="number"
                    min={9}
                    max={28}
                    value={item.fontSize}
                    onChange={(e) =>
                      setItem({
                        ...item,
                        // Lower bound waits for blur so two-digit sizes can still be typed
                        fontSize: Math.min(28, Math.max(1, Math.round(Number(e.target.value)) || 13)),
                      })
                    }
                    onBlur={() => setItem((prev) => ({ ...prev, fontSize: Math.max(9, prev.fontSize) }))}
                  />
                </div>
                <div>
                  {item.action.type === "widget" && item.action.kind === "sys_stats" ? (
                    <>
                      <label>{t("editor.metricTitleColor")}</label>
                      <ColorPicker
                        value={item.textColor || null}
                        defaultSwatch={{ color: DEFAULT_TITLE_COLOR, title: t("data.rowColorDefault") }}
                        onChange={(c) => {
                          setTextColorTouched(true);
                          setItem({ ...item, textColor: c ?? "" });
                        }}
                      />
                    </>
                  ) : item.action.type === "widget" && item.action.kind === "data" ? (
                    <>
                      <label>{t("editor.metricTitleColor")}</label>
                      <div className="hint-text">{t("editor.dataColorHint")}</div>
                    </>
                  ) : (
                    <>
                      <label>{t("editor.textColor")}</label>
                      <ColorPicker
                        value={item.textColor || "#FFFFFF"}
                        onChange={(c) => {
                          if (!c) return;
                          setTextColorTouched(true);
                          setItem({ ...item, textColor: c });
                        }}
                      />
                    </>
                  )}
                </div>
              </div>
              {item.action.type === "widget" && item.action.kind === "sys_stats" && (
                <div className="data-row-auto-color">
                  <span className="state-dots" aria-hidden="true">
                    <span className="state-dot" style={{ backgroundColor: STATE_COLORS.normal }} />
                    <span className="state-dot" style={{ backgroundColor: STATE_COLORS.load }} />
                    <span className="state-dot" style={{ backgroundColor: STATE_COLORS.high }} />
                  </span>
                  <span>{t("editor.valueColorAutoHint")}</span>
                </div>
              )}

              <div className="field-row">
                <label className="check-pill">
                  <input
                    type="checkbox"
                    checked={useCustomBg}
                    onChange={(e) => {
                      if (e.target.checked) {
                        setItem({ ...item, bgColor: "#3B4252", bgOpacity: 90 });
                      } else {
                        setItem({ ...item, bgColor: null, bgOpacity: null });
                      }
                    }}
                  />
                  {t("editor.customBg")}
                </label>
              </div>

              {useCustomBg && (
                <div className="field-row two-col">
                  <div>
                    <label>{t("editor.bgColor")}</label>
                    <input
                      type="color"
                      value={item.bgColor || "#333333"}
                      onChange={(e) => setItem({ ...item, bgColor: e.target.value })}
                    />
                  </div>
                  <div>
                    <label>{t("editor.bgOpacity", { value: item.bgOpacity ?? 90 })}</label>
                    <input
                      type="range"
                      min={0}
                      max={100}
                      value={item.bgOpacity ?? 90}
                      onChange={(e) => setItem({ ...item, bgOpacity: Number(e.target.value) })}
                    />
                  </div>
                </div>
              )}

            </>
          )}

          {shownTab === "manage" && initialItem && (
            <>
              {unsaved && <div className="hint-text">{t("editor.manageSaves")}</div>}
              {/* Other page grids and folders, each shown with its full path. The tile's own grid, its
                  own folder tree and places past the depth limit are left out. */}
              {transferTargets.length > 0 && (
                <div className="field-row">
                  <label>{t("editor.transfer")}</label>
                  <div className="inline-group">
                    <select
                      value={Math.min(transferIdx, transferTargets.length - 1)}
                      onChange={(e) => setTransferIdx(Number(e.target.value))}
                    >
                      {transferTargets.map((loc, idx) => (
                        <option key={`${loc.pageIndex}:${loc.path.join("/")}`} value={idx}>
                          {`${loc.pageIndex + 1}. ${loc.names.join(" › ")}`}
                        </option>
                      ))}
                    </select>
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() =>
                        onTransfer(slotIndex, transferTargets[Math.min(transferIdx, transferTargets.length - 1)], false, unsaved)
                      }
                    >
                      <Copy size={13} /> {t("common.duplicate")}
                    </button>
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() =>
                        onTransfer(slotIndex, transferTargets[Math.min(transferIdx, transferTargets.length - 1)], true, unsaved)
                      }
                    >
                      {t("common.move")}
                    </button>
                  </div>
                </div>
              )}

              <div className="field-row">
                <label>{t("editor.removeTitle")}</label>
                <div className="inline-group">
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => onMoveToVault(slotIndex, unsaved)}
                    title={t("editor.vaultTitle")}
                  >
                    <Archive size={14} /> {t("editor.vault")}
                  </button>
                  <button
                    type="button"
                    className="btn-danger"
                    onClick={() => onDelete(slotIndex)}
                  >
                    <Trash2 size={14} /> {t("common.delete")}
                  </button>
                </div>
                <span className="field-hint">{t("editor.vaultHint")}</span>
              </div>
            </>
          )}

          {errorMsg && <div className="status-banner">{errorMsg}</div>}
        </div>

        <div className="modal-footer">
          <span />
          <div className="inline-group">
            <button type="button" className="btn-secondary" onClick={onClose}>
              {t("common.cancel")}
            </button>
            <button type="submit" className="btn-primary" disabled={busy}>
              {t("common.save")}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
};
