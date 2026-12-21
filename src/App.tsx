import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  ChevronLeft,
  ChevronRight,
  Copy,
  FolderOpen,
  Lock,
  Minus,
  Package,
  Pencil,
  Play,
  Settings,
  Trash2,
  Unlock,
} from "lucide-react";
import { confirm as confirmDialog } from "@tauri-apps/plugin-dialog";
import { api, assetUrl, hexToRgba, stockKey } from "./api";
import { wrapConfig } from "./actionCompat";
import { resolveInitialPageIndex, resolveReloadPageIndex } from "./configReload";
import { collectDataTargets, dataKey, type DataValueState } from "./dataTile";
import {
  allTiles,
  cloneWithNewIds,
  countInside,
  firstFreeSlot,
  folderNames,
  fitsAtDepth,
  isFolder,
  pathInto,
  placeTile,
  slotsAt,
  slotsAtPath,
  takeFromVault,
  transferTargets,
  transferTile,
  updateSlotsAt,
  validPath,
  withoutKey,
  type Location,
  type NamedLocation,
  type VaultRef,
} from "./deckFolder";
import { ButtonDock } from "./components/ButtonDock";
import { ButtonEditorModal } from "./components/ButtonEditorModal";
import { ButtonTile } from "./components/ButtonTile";
import { SettingsDrawer } from "./components/SettingsDrawer";
import { useDeckWindowLayout } from "./hooks/useDeckWindowLayout";
import { createI18n, I18nProvider } from "./i18n";
import type {
  ButtonItem,
  DeckConfig,
  DiscordConfig,
  DiscordState,
  Language,
  NowPlayingInfo,
  RunningStatus,
  StockTileState,
  SystemStats,
  UpdateInfo,
  VolumeState,
} from "./types";

const HEADER_H = 34;
const FOOTER_H = 38;
const PAD_X = 14;
const PAD_Y = 10;
const DOCK_W = 256;
// Tile size in the editor's preview strip
const PREVIEW_CELL = 96;
const noop = () => {};

// Eight random characters: copying a big folder makes many ids in the same millisecond
const newTileId = () => `btn-${Date.now()}-${Math.random().toString(36).slice(2, 10).padEnd(8, "0")}`;

const noFreeSlotKey = (path: readonly string[]) => (path.length > 0 ? "toast.noFreeSlotFolder" : "toast.noFreeSlot");

function formatClock(language: Language): { time: string; date: string } {
  const now = new Date();
  const hh = String(now.getHours()).padStart(2, "0");
  const mm = String(now.getMinutes()).padStart(2, "0");
  const month = now.getMonth() + 1;
  const day = now.getDate();
  const week = new Intl.DateTimeFormat(language, { weekday: "short" }).format(now);
  return { time: `${hh}:${mm}`, date: `${month}/${day} (${week})` };
}

export const App: React.FC<{ systemLanguage: Language }> = ({ systemLanguage }) => {
  const [config, setConfig] = useState<DeckConfig | null>(null);
  // Follows Windows until the config is loaded or while it has no explicit choice
  const language = config?.language ?? systemLanguage;
  const i18n = useMemo(() => createI18n(language), [language]);
  const { t } = i18n;
  // Long-lived callbacks read the translator from a ref so a language change never re-creates them
  const tRef = useRef(t);
  tRef.current = t;
  const [pageIndex, setPageIndexState] = useState(0);
  // Slot keys from the page grid down to the open tile folder; empty on the page grid itself
  const [folderPath, setFolderPath] = useState<string[]>([]);
  // Every page switch (swipe, tab, page tile, settings) starts at that page's grid
  const setPageIndex = useCallback((next: number | ((cur: number) => number)) => {
    setPageIndexState(next);
    setFolderPath([]);
  }, []);
  const [editMode, setEditMode] = useState(false);
  const [dockOpen, setDockOpen] = useState(false);
  const [editingSlot, setEditingSlot] = useState<number | null>(null);
  const [contextMenu, setContextMenu] = useState<{ slotIndex: number; x: number; y: number } | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [dropHoverSlot, setDropHoverSlot] = useState<number | null>(null);
  const [vaultHover, setVaultHover] = useState(false);
  // Footer back button or path crumb under a dragged tile: the folder level it would move to
  const [crumbHover, setCrumbHover] = useState<number | null>(null);
  const [swipeOffset, setSwipeOffset] = useState(0);
  const [dragSwap, setDragSwap] = useState<{
    fromSlot: number | null;
    label: string;
    overSlot: number | null;
    clientX: number;
    clientY: number;
  } | null>(null);
  const [assetMap, setAssetMap] = useState<Record<string, string>>({});
  const [volumeState, setVolumeState] = useState<VolumeState | null>(null);
  const [discordState, setDiscordState] = useState<DiscordState | null>(null);
  const [nowPlaying, setNowPlaying] = useState<NowPlayingInfo | null>(null);
  const [systemStats, setSystemStats] = useState<SystemStats | null>(null);
  const [stockQuotes, setStockQuotes] = useState<Record<string, StockTileState>>({});
  const [dataValues, setDataValues] = useState<Record<string, DataValueState>>({});
  const [runningStatus, setRunningStatus] = useState<RunningStatus | null>(null);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [clockText, setClockText] = useState(() => formatClock(language));
  const [toast, setToast] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const swipeRef = useRef<{ startX: number; startY: number; swiping: boolean } | null>(null);
  const suppressClickUntilRef = useRef(0);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const dragNoActivateTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const saveInFlightRef = useRef(false);
  const saveDirtyRef = useRef(false);
  const userHiddenRef = useRef(false);
  const pollNowRef = useRef(() => {});
  const statsInFlightRef = useRef(false);
  const volPollInFlightRef = useRef(false);
  const runningInFlightRef = useRef(false);
  const mediaInFlightRef = useRef(false);
  const stockInFlightRef = useRef(false);
  const dataInFlightRef = useRef(false);
  const requestedAssetsRef = useRef(new Set<string>());
  const assetMapRef = useRef<Record<string, string>>({});
  assetMapRef.current = assetMap;
  const lastActivePageRef = useRef<number | null>(null);
  const wantNoActivateRef = useRef(true);
  const slotDragPendingRef = useRef<{
    fromSlot: number;
    label: string;
    startX: number;
    startY: number;
    active: boolean;
  } | null>(null);
  const dockDragPendingRef = useRef<{
    item: ButtonItem;
    from: VaultRef | null;
    startX: number;
    startY: number;
    active: boolean;
  } | null>(null);

  const configRef = useRef<DeckConfig | null>(null);
  configRef.current = config;
  const pageIndexRef = useRef(pageIndex);
  pageIndexRef.current = pageIndex;
  const currentPage = config?.pages[pageIndex] ?? config?.pages[0];
  // The open folder can vanish under the path (deleted, moved, an import, a page delete): fall
  // back to the deepest folder that still exists
  const viewPath = useMemo(
    () => (currentPage ? validPath(currentPage.slots, folderPath) : []),
    [currentPage, folderPath]
  );
  const viewKey = viewPath.join("/");
  const viewSlots = (currentPage && slotsAtPath(currentPage.slots, viewPath)) || currentPage?.slots || {};
  const folderPathRef = useRef(viewPath);
  folderPathRef.current = viewPath;
  const viewLoc = (): Location => ({ pageIndex: pageIndexRef.current, path: folderPathRef.current });
  useEffect(() => {
    if (viewPath.length !== folderPath.length) setFolderPath(viewPath);
  }, [viewPath, folderPath]);

  const showToast = useCallback((msg: string, durationMs = 2400) => {
    setToast(msg);
    setTimeout(() => setToast((cur) => (cur === msg ? null : cur)), durationMs);
  }, []);

  // Single save path: one request at a time, always writing the latest config
  const flushSave = useCallback(async () => {
    const latest = configRef.current;
    if (saveInFlightRef.current || !saveDirtyRef.current || !latest) return;
    saveDirtyRef.current = false;
    saveInFlightRef.current = true;
    try {
      await api.saveConfig(latest);
    } catch (e) {
      showToast(tRef.current("toast.saveFailed", { error: String(e) }));
    } finally {
      saveInFlightRef.current = false;
      // Changed while saving and no debounce timer left to pick it up
      if (saveDirtyRef.current && !saveTimerRef.current) {
        void flushSave();
      }
    }
  }, [showToast]);

  const persistConfig = useCallback(
    (next: DeckConfig) => {
      configRef.current = next;
      setConfig(next);
      saveDirtyRef.current = true;
      if (saveTimerRef.current) clearTimeout(saveTimerRef.current);
      saveTimerRef.current = setTimeout(() => {
        saveTimerRef.current = null;
        void flushSave();
      }, 220);
    },
    [flushSave]
  );

  const {
    dockMounted,
    dockExpanded,
    dockOnLeft,
    modalVisible,
    shellRect,
    renderedModal,
    modalOpen,
    syncHomeFromConfig,
  } = useDeckWindowLayout({
    config,
    configRef,
    persistConfig,
    dockOpen,
    settingsOpen,
    editingSlot,
    headerH: HEADER_H,
    footerH: FOOTER_H,
    padX: PAD_X,
    padY: PAD_Y,
    dockW: DOCK_W,
  });

  const reloadConfig = useCallback(async () => {
    const loaded = await api.getConfig();
    setLoadError(null);
    lastActivePageRef.current = loaded.activePage ?? null;
    setPageIndex(resolveInitialPageIndex(loaded.activePage, loaded.pages.length));
    syncHomeFromConfig(loaded);
    setConfig(loaded);
    api
      .takeConfigNotice()
      .then((notice) => {
        // Long enough to read the backup path
        if (notice) showToast(notice, 20000);
      })
      .catch(() => {});
  }, [syncHomeFromConfig, showToast, setPageIndex]);

  const applyExternalConfig = useCallback(
    (incoming: DeckConfig) => {
      const wrapped = wrapConfig(incoming);
      // Do not call persistConfig or mark dirty: external reloads must never echo a save back.
      configRef.current = wrapped;
      syncHomeFromConfig(wrapped);
      setConfig(wrapped);
      // Drop unresolved cache entries so icons written alongside an external edit resolve promptly.
      for (const rel of Array.from(requestedAssetsRef.current)) {
        if (!assetMapRef.current[rel]) requestedAssetsRef.current.delete(rel);
      }
      const nextActive = wrapped.activePage ?? null;
      const nextPage = resolveReloadPageIndex(
        pageIndexRef.current,
        lastActivePageRef.current,
        nextActive,
        wrapped.pages.length
      );
      lastActivePageRef.current = nextActive;
      if (nextPage !== null && nextPage !== pageIndexRef.current) {
        setPageIndex(nextPage);
      }
      pollNowRef.current();
    },
    [syncHomeFromConfig, setPageIndex]
  );

  // Initial config and Discord state load
  useEffect(() => {
    reloadConfig().catch((e) => {
      setLoadError(String(e));
      showToast(tRef.current("app.configLoadError", { error: String(e) }));
    });
    api.getDiscordState().then(setDiscordState).catch(() => {});
  }, [reloadConfig, showToast]);

  // Auto-check GitHub releases once on startup
  const checkedUpdateRef = useRef(false);
  useEffect(() => {
    if (!config || checkedUpdateRef.current) return;
    checkedUpdateRef.current = true;
    if (config.autoCheckUpdate === false) return;
    const timer = setTimeout(() => {
      api
        .checkUpdate()
        .then((info) => {
          setUpdateInfo(info);
        })
        .catch(() => {});
    }, 3500);
    return () => clearTimeout(timer);
  }, [config]);

  // Listen tray and Discord push events
  useEffect(() => {
    const u1 = listen("open-settings", () => {
      userHiddenRef.current = false;
      setSettingsOpen(true);
      pollNowRef.current();
    });
    const u2 = listen("tray-show", () => {
      userHiddenRef.current = false;
      pollNowRef.current();
    });
    const u3 = listen("tray-hide", () => {
      userHiddenRef.current = true;
    });
    const u4 = listen<DiscordState>("discord-state", (e) => {
      setDiscordState(e.payload);
    });
    const u5 = listen<DiscordConfig>("discord-config-updated", (e) => {
      setConfig((prev) => (prev ? { ...prev, discord: e.payload } : prev));
    });
    const u6 = listen<DeckConfig>("config-reloaded", (e) => {
      applyExternalConfig(e.payload);
    });
    return () => {
      u1.then((fn) => fn());
      u2.then((fn) => fn());
      u3.then((fn) => fn());
      u4.then((fn) => fn());
      u5.then((fn) => fn());
      u6.then((fn) => fn());
    };
  }, [applyExternalConfig]);

  // Poll live status (volume, running processes, SMTC, CPU/RAM, clock)
  useEffect(() => {
    const poll = () => {
      // Nothing to refresh while the window sits hidden in the tray
      if (userHiddenRef.current || document.hidden) return;
      const cur = configRef.current;
      if (!cur) return;
      const page = cur.pages[pageIndexRef.current] ?? cur.pages[0];
      if (!page) return;
      // Only the open grid: tiles in closed folders and other pages are not polled
      const items = Object.values(slotsAtPath(page.slots, folderPathRef.current) ?? page.slots);

      const procs: string[] = [];
      const stockTargets = new Map<string, { market: string; symbol: string }>();
      let needMedia = false;
      let needStats = false;
      let needVol = false;

      for (const b of items) {
        if (b.action.type === "app" && !b.action.noWindowWait) {
          const pn =
            b.action.procName || b.action.exe.split(/[\\/]/).pop()?.replace(/\.exe$/i, "") || "";
          if (pn) procs.push(pn);
        } else if (b.action.type === "volume") {
          needVol = true;
        } else if (b.action.type === "media") {
          needMedia = true;
        } else if (b.action.type === "widget") {
          if (b.action.kind === "now_playing") needMedia = true;
          if (b.action.kind === "stock" && b.action.market && b.action.symbol) {
            const target = { market: b.action.market, symbol: b.action.symbol };
            stockTargets.set(stockKey(target.market, target.symbol), target);
          }
          if (b.action.kind === "sys_stats") needStats = true;
        }
      }

      const uniqProcs = procs.length > 1 ? Array.from(new Set(procs)) : procs;

      if (needVol && !volPollInFlightRef.current) {
        volPollInFlightRef.current = true;
        api
          .getVolumeState()
          .then((next) =>
            setVolumeState((prev) =>
              prev &&
              prev.level === next.level &&
              prev.muted === next.muted &&
              prev.micMuted === next.micMuted
                ? prev
                : next
            )
          )
          .catch(() => {})
          .finally(() => {
            volPollInFlightRef.current = false;
          });
      }
      if (uniqProcs.length > 0 && !runningInFlightRef.current) {
        runningInFlightRef.current = true;
        api
          .getRunningStatus(uniqProcs)
          .then((next) =>
            setRunningStatus((prev) =>
              prev &&
              prev.foregroundProc === next.foregroundProc &&
              prev.running.length === next.running.length &&
              prev.running.every((v, i) => v === next.running[i])
                ? prev
                : next
            )
          )
          .catch(() => {})
          .finally(() => {
            runningInFlightRef.current = false;
          });
      }
      if (needMedia && !mediaInFlightRef.current) {
        mediaInFlightRef.current = true;
        api
          .getNowPlaying()
          .then((next) =>
            setNowPlaying((prev) => {
              if (!prev && !next) return prev;
              if (
                prev &&
                next &&
                prev.title === next.title &&
                prev.artist === next.artist &&
                prev.playing === next.playing
              ) {
                return prev;
              }
              return next;
            })
          )
          .catch(() => {})
          .finally(() => {
            mediaInFlightRef.current = false;
          });
      }
      // The backend fetches each symbol once on its own schedule; this only reads its cache
      if (stockTargets.size > 0 && !stockInFlightRef.current) {
        stockInFlightRef.current = true;
        api
          .getStockQuotes(Array.from(stockTargets.values()))
          .then((next) =>
            setStockQuotes((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next))
          )
          .catch(() => {})
          .finally(() => {
            stockInFlightRef.current = false;
          });
      }
      // Same as stocks: the backend fetches each URL on its own schedule, this reads its cache
      const dataTargets = collectDataTargets(items.map((b) => b.action));
      if (dataTargets.length > 0 && !dataInFlightRef.current) {
        dataInFlightRef.current = true;
        api
          .getDataValues(dataTargets)
          .then((vals) => {
            const next = Object.fromEntries(dataTargets.map((tg, i) => [dataKey(tg.url, tg.pointer), vals[i]]));
            setDataValues((prev) => (JSON.stringify(prev) === JSON.stringify(next) ? prev : next));
          })
          .catch(() => {})
          .finally(() => {
            dataInFlightRef.current = false;
          });
      }
      if (needStats && !statsInFlightRef.current) {
        statsInFlightRef.current = true;
        api
          .getSystemStats()
          .then((next) =>
            setSystemStats((prev) =>
              prev &&
              prev.cpuPercent === next.cpuPercent &&
              prev.memPercent === next.memPercent &&
              prev.cpuClockMhz === next.cpuClockMhz &&
              prev.gpuPercent === next.gpuPercent &&
              prev.gpuTempC === next.gpuTempC &&
              prev.gpuClockMhz === next.gpuClockMhz &&
              prev.vramPercent === next.vramPercent
                ? prev
                : next
            )
          )
          .catch(() => {})
          .finally(() => {
            statsInFlightRef.current = false;
          });
      }
      const nextClk = formatClock(language);
      setClockText((prev) =>
        prev.time === nextClk.time && prev.date === nextClk.date ? prev : nextClk
      );
    };

    pollNowRef.current = poll;
    poll();
    const timer = setInterval(poll, 2500);
    document.addEventListener("visibilitychange", poll);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [pageIndex, viewKey, config?.pages, language]);

  // Selects language-specific glyph fallbacks for CJK text
  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);

  // Win+D defense handled natively on a Rust background thread (zero JS IPC polling)
  useEffect(() => {
    if (!config) return;
    api.setDesktopLayer(config.window.desktopLayer, config.window.alwaysOnTop).catch(() => {});
  }, [config !== null, config?.window.desktopLayer, config?.window.alwaysOnTop]);

  // Toggle WS_EX_NOACTIVATE so touching buttons doesn't steal focus from active apps
  const wantNoActivate = !modalOpen && !editMode && !dockOpen;
  wantNoActivateRef.current = wantNoActivate;
  useEffect(() => {
    if (!config) return;
    if (!wantNoActivate && dragNoActivateTimerRef.current) {
      clearTimeout(dragNoActivateTimerRef.current);
      dragNoActivateTimerRef.current = null;
    }
    api.setNoActivate(wantNoActivate).catch(() => {});
  }, [config !== null, wantNoActivate]);

  useEffect(() => {
    return () => {
      if (dragNoActivateTimerRef.current) {
        clearTimeout(dragNoActivateTimerRef.current);
      }
    };
  }, []);

  // Resolve relative asset paths -> absolute paths for convertFileSrc
  useEffect(() => {
    if (!config) return;
    const rels = new Set<string>();
    if (config.theme.backgroundImage) rels.add(config.theme.backgroundImage);
    // Tiles inside folders too, at every level, in pages and in the vault
    const vaultTiles = allTiles(Object.fromEntries((config.vault ?? []).map((v, i) => [String(i), v])));
    for (const b of [...config.pages.flatMap((p) => allTiles(p.slots)), ...vaultTiles]) {
      if (b.iconPath) rels.add(b.iconPath);
    }
    // Each path is requested once, so a failed resolve is never retried in a loop
    const missing = Array.from(rels).filter((r) => !requestedAssetsRef.current.has(r));
    if (missing.length === 0) return;
    missing.forEach((r) => requestedAssetsRef.current.add(r));

    Promise.all(
      missing.map(async (rel) => {
        try {
          const abs = await api.resolveAsset(rel);
          return [rel, abs] as const;
        } catch {
          return [rel, ""] as const;
        }
      })
    ).then((pairs) => {
      const resolved = pairs.filter(([, abs]) => abs);
      if (resolved.length > 0) {
        setAssetMap((prev) => ({ ...prev, ...Object.fromEntries(resolved) }));
      }
    });
  }, [config]);

  // Sync alwaysOnTop changes
  useEffect(() => {
    if (!config) return;
    getCurrentWindow().setAlwaysOnTop(config.window.alwaysOnTop).catch(() => {});
  }, [config?.window.alwaysOnTop]);

  // Find slot index under CSS client position
  const findSlotAtClientPos = useCallback((cx: number, cy: number): number | null => {
    const tiles = document.querySelectorAll<HTMLElement>("[data-slot-index]");
    for (const el of tiles) {
      const rect = el.getBoundingClientRect();
      if (cx >= rect.left && cx <= rect.right && cy >= rect.top && cy <= rect.bottom) {
        const idx = Number(el.dataset.slotIndex);
        if (!Number.isNaN(idx)) return idx;
      }
    }
    return null;
  }, []);

  // Folder level of the footer back button or path crumb under a point (data-crumb-level)
  const findCrumbAt = useCallback((cx: number, cy: number): number | null => {
    const els = document.querySelectorAll<HTMLElement>("[data-crumb-level]");
    for (const el of els) {
      const rect = el.getBoundingClientRect();
      if (cx >= rect.left && cx <= rect.right && cy >= rect.top && cy <= rect.bottom) {
        const level = Number(el.dataset.crumbLevel);
        if (!Number.isNaN(level)) return level;
      }
    }
    return null;
  }, []);

  const isOverVaultDrop = useCallback((cx: number, cy: number): boolean => {
    const el = document.querySelector<HTMLElement>('[data-vault-drop="true"]');
    if (!el) return false;
    const rect = el.getBoundingClientRect();
    return cx >= rect.left && cx <= rect.right && cy >= rect.top && cy <= rect.bottom;
  }, []);

  // Find slot index under physical position from Tauri drag-drop
  const findSlotAtPhysicalPos = useCallback(
    (physX: number, physY: number): number | null => {
      const dpr = window.devicePixelRatio || 1;
      return findSlotAtClientPos(physX / dpr, physY / dpr);
    },
    [findSlotAtClientPos]
  );

  // Tauri native drag-and-drop (.lnk, .exe, folder, .url, image)
  useEffect(() => {
    const webview = getCurrentWebview();
    const unlistenPromise = webview.onDragDropEvent(async (event) => {
      const payload = event.payload;
      if (payload.type === "leave") {
        setDropHoverSlot(null);
        return;
      }
      if (payload.type === "over" || payload.type === "enter") {
        const slot = findSlotAtPhysicalPos(payload.position.x, payload.position.y);
        setDropHoverSlot(slot);
        return;
      }
      if (payload.type === "drop") {
        setDropHoverSlot(null);
        const initCfg = configRef.current;
        if (!initCfg) return;
        if (initCfg.window.locked) {
          showToast(tRef.current("toast.lockedDrop"));
          return;
        }

        // Dropped files land in the grid that was open at the drop, page or folder
        const dropLoc = viewLoc();
        let targetSlot = findSlotAtPhysicalPos(payload.position.x, payload.position.y);
        const addedEntries: Array<{ slot: number | null; item: ButtonItem }> = [];
        const iconUpdates: Array<{ slot: number; iconPath: string }> = [];
        let bgRel: string | null = null;

        for (const droppedPath of payload.paths) {
          try {
            const resolved = await api.inspectDrop(droppedPath);
            const curAfter = configRef.current;
            const slotsAfter = curAfter ? slotsAt(curAfter.pages, dropLoc) : null;
            if (resolved.kind === "image") {
              const target = targetSlot !== null ? slotsAfter?.[String(targetSlot)] : undefined;
              if (targetSlot !== null && target) {
                const rel = await api.importImage(droppedPath, "icon");
                iconUpdates.push({ slot: targetSlot, iconPath: rel });
                showToast(tRef.current("toast.iconChanged", { label: target.label }));
              } else if (!bgRel) {
                bgRel = await api.importImage(droppedPath, "bg");
                showToast(tRef.current("toast.bgApplied"));
              }
              continue;
            }

            const newBtn: ButtonItem = {
              id: newTileId(),
              label: resolved.label,
              showLabel: true,
              fontSize: 13,
              textColor: "#FFFFFF",
              bgColor: null,
              bgOpacity: null,
              iconPath: resolved.iconPath,
              badge: null,
              accentColor: null,
              action:
                resolved.kind === "folder"
                  ? { type: "folder", path: resolved.exe }
                  : resolved.kind === "url"
                  ? { type: "url", url: resolved.url }
                  : {
                      type: "app",
                      exe: resolved.exe,
                      args: resolved.args,
                      workDir: resolved.workDir,
                      procName: resolved.procName,
                      toggleMinimize: false,
                    },
            };
            addedEntries.push({ slot: targetSlot, item: newBtn });
            showToast(tRef.current("toast.registered", { label: newBtn.label }));
            targetSlot = null;
          } catch (e) {
            showToast(tRef.current("toast.registerFailed", { error: String(e) }));
          }
        }

        const cur = configRef.current;
        if (!cur) return;
        const curStyle = cur.theme.buttonStyle ?? "solid";
        const nextTheme: DeckConfig["theme"] = bgRel
          ? {
              ...cur.theme,
              backgroundType: "image",
              backgroundImage: bgRel,
              buttonStyle: curStyle === "solid" ? "glass" : curStyle,
              backgroundBlur: cur.theme.backgroundBlur === 8 ? 2 : cur.theme.backgroundBlur,
              backgroundDim: cur.theme.backgroundDim === 35 ? 20 : cur.theme.backgroundDim,
            }
          : cur.theme;

        const dropSlots = slotsAt(cur.pages, dropLoc);
        if (!dropSlots || (iconUpdates.length === 0 && addedEntries.length === 0)) {
          if (bgRel) persistConfig({ ...cur, theme: nextTheme });
          return;
        }
        const totalSlots = cur.grid.columns * cur.grid.rows;
        const nextSlots = { ...dropSlots };
        let nextVault = cur.vault ?? [];

        for (const upd of iconUpdates) {
          if (nextSlots[String(upd.slot)]) {
            nextSlots[String(upd.slot)] = {
              ...nextSlots[String(upd.slot)],
              iconPath: upd.iconPath,
            };
          }
        }
        for (const entry of addedEntries) {
          let slotToUse = entry.slot;
          if (slotToUse === null) {
            for (let i = 0; i < totalSlots; i++) {
              if (!nextSlots[String(i)]) {
                slotToUse = i;
                break;
              }
            }
          }
          if (slotToUse === null) {
            showToast(tRef.current(noFreeSlotKey(dropLoc.path)));
            break;
          }
          // A drop onto an occupied tile moves the old button to the vault
          const displaced = nextSlots[String(slotToUse)];
          if (displaced) {
            nextVault = [...nextVault, displaced];
            showToast(
              tRef.current("toast.placedDisplaced", {
                label: entry.item.label,
                displaced: displaced.label,
              })
            );
          }
          nextSlots[String(slotToUse)] = entry.item;
        }

        const nextPages = updateSlotsAt(cur.pages, dropLoc, () => nextSlots);
        persistConfig({ ...cur, theme: nextTheme, pages: nextPages, vault: nextVault });
      }
    });

    return () => {
      unlistenPromise.then((fn) => fn());
    };
  }, [findSlotAtPhysicalPos, persistConfig, showToast]);

  const volInFlightRef = useRef(false);
  const pendingVolDeltaRef = useRef(0);

  const flushVolumeDelta = useCallback(async () => {
    if (volInFlightRef.current) return;
    const delta = pendingVolDeltaRef.current;
    if (delta === 0) return;
    pendingVolDeltaRef.current = 0;
    volInFlightRef.current = true;
    try {
      const res = await api.executeAction({
        type: "volume",
        command: delta > 0 ? "up" : "down",
        step: Math.min(25, Math.abs(delta)),
        target: "speaker",
      });
      if (res.volume) {
        setVolumeState(res.volume);
      }
    } catch {
      // Ignore transient errors during rapid wheel or hold adjustments
    } finally {
      volInFlightRef.current = false;
      if (pendingVolDeltaRef.current !== 0) {
        void flushVolumeDelta();
      }
    }
  }, []);

  const handleVolumeStep = useCallback(
    (command: "up" | "down", step: number) => {
      pendingVolDeltaRef.current += command === "up" ? step : -step;
      void flushVolumeDelta();
    },
    [flushVolumeDelta]
  );

  const handleExecute = useCallback(
    async (item: ButtonItem, slotIdx?: number) => {
      if (Date.now() < suppressClickUntilRef.current) return;
      if (item.action.type === "page") {
        const cur = configRef.current;
        if (cur && item.action.pageIndex >= 0 && item.action.pageIndex < cur.pages.length) {
          setPageIndex(item.action.pageIndex);
        }
        return;
      }
      // A folder opens in place; the footer then offers the way back
      if (item.action.type === "deck_folder") {
        const next = slotIdx === undefined ? null : pathInto(folderPathRef.current, String(slotIdx));
        if (next) setFolderPath(next);
        return;
      }
      if (item.action.type === "widget") {
        return;
      }
      // A tile from a newer version is shown but never run
      if (item.action.type === "unsupported") {
        showToast(tRef.current("tile.unsupported"));
        return;
      }
      try {
        const res = await api.executeAction(item.action);
        if (res.volume) {
          setVolumeState(res.volume);
        }
        if (res.message) {
          showToast(res.message);
        }
      } catch (e) {
        showToast(tRef.current("toast.execError", { error: String(e) }));
      }
    },
    [showToast, setPageIndex]
  );

  const handleEditSlot = useCallback((slotIdx: number) => {
    setEditingSlot(slotIdx);
  }, []);

  // Replaces the open grid's slots with f(slots) in the latest config
  const updateViewSlots = (f: (slots: Record<string, ButtonItem>) => Record<string, ButtonItem>) => {
    const cur = configRef.current;
    if (!cur) return;
    persistConfig({ ...cur, pages: updateSlotsAt(cur.pages, viewLoc(), f) });
  };

  const noFreeSlotText = () => tRef.current(noFreeSlotKey(folderPathRef.current));

  // What the editor shows, kept while it fades out after closing: by then the open grid may be
  // the folder just opened from it, where the same slot holds another tile or none
  const editorShownRef = useRef<{
    key: string;
    item: ButtonItem | undefined;
    depth: number;
    targets: NamedLocation[];
  } | null>(null);

  const handleSaveSlot = (slotIdx: number, item: ButtonItem) => {
    updateViewSlots((slots) => ({ ...slots, [String(slotIdx)]: item }));
    if (editorShownRef.current) editorShownRef.current = { ...editorShownRef.current, item };
    setEditingSlot(null);
  };

  // Saves the folder tile from the editor, then opens it to edit the tiles inside
  const handleOpenFolderFromEditor = (slotIdx: number, item: ButtonItem) => {
    const next = pathInto(folderPathRef.current, String(slotIdx));
    handleSaveSlot(slotIdx, item);
    if (next) setFolderPath(next);
  };

  // A folder takes its tiles with it, so a non-empty one asks first
  const handleDeleteSlot = async (slotIdx: number) => {
    const target = configRef.current && slotsAt(configRef.current.pages, viewLoc())?.[String(slotIdx)];
    if (!target) return;
    const inside = countInside(target);
    if (inside > 0) {
      const ok = await confirmDialog(t("folder.deleteConfirm", { name: target.label, count: inside }), {
        title: t("common.delete"),
        kind: "warning",
        okLabel: t("common.delete"),
        cancelLabel: t("common.cancel"),
      }).catch(() => false);
      if (!ok) return;
    }
    updateViewSlots((slots) => withoutKey(slots, String(slotIdx)));
    setEditingSlot(null);
  };

  const handleDuplicateSlot = (slotIdx: number) => {
    const src = viewSlots[String(slotIdx)];
    if (!src || !config) return;
    const freeSlot = firstFreeSlot(viewSlots, config.grid.columns * config.grid.rows);
    if (freeSlot === null) {
      showToast(noFreeSlotText());
      return;
    }
    // Fresh ids inside a copied folder as well
    updateViewSlots((slots) => ({ ...slots, [String(freeSlot)]: cloneWithNewIds(src, newTileId) }));
    showToast(t("toast.duplicated", { label: src.label }));
  };

  const handleOpenContextMenu = useCallback((slotIdx: number, e: React.MouseEvent) => {
    const menuW = 176;
    const menuH = 204;
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - menuW - 8));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - menuH - 8));
    setContextMenu({ slotIndex: slotIdx, x, y });
  }, []);

  useEffect(() => {
    if (!contextMenu) return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as HTMLElement | null;
      if (target?.closest(".tile-context-menu")) return;
      setContextMenu(null);
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") setContextMenu(null);
    };
    const onBlur = () => setContextMenu(null);
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("blur", onBlur);
    };
  }, [contextMenu]);

  useEffect(() => {
    setContextMenu(null);
  }, [pageIndex, viewKey, modalOpen]);

  // `edited`: the editor's unsaved changes, saved with the move
  const handleMoveToVault = (slotIdx: number, edited?: ButtonItem) => {
    const cur = configRef.current;
    if (!cur) return;
    const loc = viewLoc();
    const stored = slotsAt(cur.pages, loc)?.[String(slotIdx)];
    if (!stored) return;
    const target = edited ?? stored;
    // A folder goes to the vault whole, with every tile inside
    const nextPages = updateSlotsAt(cur.pages, loc, (slots) => withoutKey(slots, String(slotIdx)));
    const nextVault = [...(cur.vault ?? []), target];
    persistConfig({ ...cur, pages: nextPages, vault: nextVault });
    setEditingSlot(null);
    setDockOpen(true);
    showToast(tRef.current("toast.movedToVault", { label: target.label }));
  };

  // Deletes one vault entry for good. A folder takes its tiles with it, so a non-empty one asks
  // first, as on the grid.
  const handleRemoveFromVault = async (from: VaultRef) => {
    const target = configRef.current && takeFromVault(configRef.current.vault ?? [], from.index, from.id).item;
    if (!target) return;
    const inside = countInside(target);
    if (inside > 0) {
      const ok = await confirmDialog(tRef.current("folder.deleteConfirm", { name: target.label, count: inside }), {
        title: tRef.current("common.delete"),
        kind: "warning",
        okLabel: tRef.current("common.delete"),
        cancelLabel: tRef.current("common.cancel"),
      }).catch(() => false);
      if (!ok) return;
    }
    // The config may have changed while the dialog was open
    const cur = configRef.current;
    if (!cur) return;
    persistConfig({ ...cur, vault: takeFromVault(cur.vault ?? [], from.index, from.id).vault });
  };

  const placeDockItemAtSlot = (item: ButtonItem, targetSlot: number, from: VaultRef | null) => {
    const cur = configRef.current;
    if (!cur) return;
    // Null also for a folder from the vault too tall for this grid. The dock already turns its
    // take-out off and says why, so nothing is announced.
    const placed = placeTile(cur.pages, cur.vault ?? [], viewLoc(), targetSlot, item, from);
    if (!placed) return;
    persistConfig({ ...cur, pages: placed.pages, vault: placed.vault });
    showToast(
      placed.displaced
        ? tRef.current("toast.placedDisplaced", { label: item.label, displaced: placed.displaced.label })
        : tRef.current("toast.added", { label: item.label })
    );
  };

  const handleQuickInsertFromDock = (item: ButtonItem, from?: VaultRef) => {
    if (!config) return;
    const freeSlot = firstFreeSlot(viewSlots, config.grid.columns * config.grid.rows);
    if (freeSlot === null) {
      showToast(noFreeSlotText());
      return;
    }
    placeDockItemAtSlot(item, freeSlot, from ?? null);
  };

  // Copies or moves a tile of the open grid to another page grid or folder (first free slot).
  // `edited`: the editor's unsaved changes, saved to the tile first.
  const transferFromView = (slotIdx: number, target: Location, move: boolean, place: string, edited?: ButtonItem) => {
    const cur = configRef.current;
    if (!cur) return;
    const loc = viewLoc();
    const res = transferTile(
      edited ? updateSlotsAt(cur.pages, loc, (s) => ({ ...s, [String(slotIdx)]: edited })) : cur.pages,
      loc,
      String(slotIdx),
      target,
      cur.grid.columns * cur.grid.rows,
      move,
      newTileId
    );
    if (!res.ok) {
      if (res.reason === "full") {
        showToast(
          target.path.length > 0
            ? tRef.current("toast.folderFull", { folder: place })
            : tRef.current("toast.pageFull", { page: place })
        );
      }
      // "depth": the move list leaves such places out, so nothing is announced
      return;
    }
    persistConfig({ ...cur, pages: res.pages });
    setEditingSlot(null);
    showToast(
      target.path.length > 0
        ? tRef.current(move ? "toast.movedToFolder" : "toast.copiedToFolder", { folder: place })
        : tRef.current(move ? "toast.movedToPage" : "toast.copiedToPage", { page: place })
    );
  };

  // A tile dragged onto the back button or a path crumb moves up to that level
  const handleMoveToLevel = (slotIdx: number, level: number) => {
    const loc = viewLoc();
    if (level >= loc.path.length) return;
    const cur = configRef.current;
    const page = cur?.pages[loc.pageIndex];
    if (!page) return;
    const names = folderNames(page, loc.path, tRef.current("folder.untitled"));
    transferFromView(slotIdx, { pageIndex: loc.pageIndex, path: loc.path.slice(0, level) }, true, names[level]);
  };

  const handleSwapSlot = (fromSlot: number, toSlot: number) => {
    if (fromSlot === toSlot) return;
    updateViewSlots((slots) => {
      const nextSlots = { ...slots };
      const fromItem = nextSlots[String(fromSlot)];
      const toItem = nextSlots[String(toSlot)];
      if (fromItem) nextSlots[String(toSlot)] = fromItem;
      else delete nextSlots[String(toSlot)];
      if (toItem) nextSlots[String(fromSlot)] = toItem;
      else delete nextSlots[String(fromSlot)];
      return nextSlots;
    });
  };

  const handleSwapSlotRef = useRef(handleSwapSlot);
  handleSwapSlotRef.current = handleSwapSlot;
  const handleMoveToVaultRef = useRef(handleMoveToVault);
  handleMoveToVaultRef.current = handleMoveToVault;
  const placeDockItemRef = useRef(placeDockItemAtSlot);
  placeDockItemRef.current = placeDockItemAtSlot;
  const handleMoveToLevelRef = useRef(handleMoveToLevel);
  handleMoveToLevelRef.current = handleMoveToLevel;

  const handleStartSlotDrag = useCallback((slotIdx: number, e: React.PointerEvent) => {
    const cur = configRef.current;
    const lbl = (cur && slotsAt(cur.pages, viewLoc())?.[String(slotIdx)]?.label) ?? "";
    slotDragPendingRef.current = {
      fromSlot: slotIdx,
      label: lbl,
      startX: e.clientX,
      startY: e.clientY,
      active: false,
    };
  }, []);

  const handleStartDockDrag = useCallback(
    (item: ButtonItem, from: VaultRef | null, e: React.PointerEvent) => {
      dockDragPendingRef.current = {
        item,
        from,
        startX: e.clientX,
        startY: e.clientY,
        active: false,
      };
    },
    []
  );

  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      const p = slotDragPendingRef.current;
      if (p) {
        const dist = Math.hypot(e.clientX - p.startX, e.clientY - p.startY);
        if (!p.active && dist >= 8) {
          p.active = true;
        }
        if (p.active) {
          const overVault = isOverVaultDrop(e.clientX, e.clientY);
          setVaultHover(overVault);
          const overCrumb = overVault ? null : findCrumbAt(e.clientX, e.clientY);
          setCrumbHover(overCrumb);
          const overSlot = overVault || overCrumb !== null ? null : findSlotAtClientPos(e.clientX, e.clientY);
          setDragSwap({
            fromSlot: p.fromSlot,
            label: p.label,
            overSlot,
            clientX: e.clientX,
            clientY: e.clientY,
          });
        }
        return;
      }

      const d = dockDragPendingRef.current;
      if (d) {
        const dist = Math.hypot(e.clientX - d.startX, e.clientY - d.startY);
        if (!d.active && dist >= 8) {
          d.active = true;
        }
        if (d.active) {
          const overSlot = findSlotAtClientPos(e.clientX, e.clientY);
          setDragSwap({
            fromSlot: null,
            label: d.item.label,
            overSlot,
            clientX: e.clientX,
            clientY: e.clientY,
          });
        }
        return;
      }

      const s = swipeRef.current;
      if (s) {
        const dx = e.clientX - s.startX;
        const dy = e.clientY - s.startY;
        if (!s.swiping && Math.abs(dx) > 14 && Math.abs(dx) > Math.abs(dy) * 1.15) {
          s.swiping = true;
        }
        if (s.swiping) {
          setSwipeOffset(Math.max(-90, Math.min(90, dx * 0.45)));
        }
      }
    };

    const onUp = (e: PointerEvent) => {
      const p = slotDragPendingRef.current;
      if (p) {
        slotDragPendingRef.current = null;
        setDragSwap(null);
        setVaultHover(false);
        setCrumbHover(null);

        if (p.active) {
          if (isOverVaultDrop(e.clientX, e.clientY)) {
            handleMoveToVaultRef.current(p.fromSlot);
            return;
          }
          const level = findCrumbAt(e.clientX, e.clientY);
          if (level !== null) {
            handleMoveToLevelRef.current(p.fromSlot, level);
            return;
          }
          const overSlot = findSlotAtClientPos(e.clientX, e.clientY);
          if (overSlot !== null && overSlot !== p.fromSlot) {
            handleSwapSlotRef.current(p.fromSlot, overSlot);
          }
        } else {
          setEditingSlot(p.fromSlot);
        }
        return;
      }

      const d = dockDragPendingRef.current;
      if (d) {
        dockDragPendingRef.current = null;
        setDragSwap(null);
        if (d.active) {
          const overSlot = findSlotAtClientPos(e.clientX, e.clientY);
          if (overSlot !== null) {
            placeDockItemRef.current(d.item, overSlot, d.from);
          }
        }
        return;
      }

      const s = swipeRef.current;
      if (s) {
        swipeRef.current = null;
        const dx = e.clientX - s.startX;
        setSwipeOffset(0);
        if (s.swiping && Math.abs(dx) >= 42) {
          suppressClickUntilRef.current = Date.now() + 260;
          // Inside a folder a swipe to the right goes back one level; pages do not turn there
          if (folderPathRef.current.length > 0) {
            if (dx > 0) setFolderPath(folderPathRef.current.slice(0, -1));
            return;
          }
          const total = configRef.current?.pages.length ?? 1;
          const curIdx = pageIndexRef.current;
          if (dx < 0 && curIdx < total - 1) {
            setPageIndex(curIdx + 1);
          } else if (dx > 0 && curIdx > 0) {
            setPageIndex(curIdx - 1);
          }
        }
      }
    };

    const onCancel = () => {
      slotDragPendingRef.current = null;
      dockDragPendingRef.current = null;
      swipeRef.current = null;
      setDragSwap(null);
      setVaultHover(false);
      setCrumbHover(null);
      setSwipeOffset(0);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
    };
  }, [findSlotAtClientPos, isOverVaultDrop, findCrumbAt, setPageIndex]);

  const panelBgStyle = useMemo<React.CSSProperties>(() => {
    if (!config) return {};
    const { theme } = config;
    if (theme.backgroundType === "image" && theme.backgroundImage) {
      return { backgroundColor: "transparent" };
    }
    if (theme.backgroundType === "gradient") {
      return {
        background: `linear-gradient(155deg, ${hexToRgba(
          theme.backgroundColor,
          theme.backgroundOpacity
        )}, ${hexToRgba(theme.gradientEndColor, theme.backgroundOpacity)})`,
      };
    }
    return {
      backgroundColor: hexToRgba(theme.backgroundColor, theme.backgroundOpacity),
    };
  }, [config]);

  if (!config || !currentPage) {
    return (
      <div className="loading-shell" style={{ flexDirection: "column", gap: 10, padding: 16 }}>
        <span>
          {loadError === null ? t("app.loading") : t("app.configLoadError", { error: loadError })}
        </span>
        {loadError && (
          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className="btn-primary"
              onClick={() =>
                reloadConfig().catch((e) => setLoadError(String(e)))
              }
            >
              {t("app.retry")}
            </button>
            <button
              type="button"
              className="btn-secondary"
              onClick={() => getCurrentWindow().hide()}
            >
              {t("app.hide")}
            </button>
          </div>
        )}
      </div>
    );
  }

  const totalSlots = config.grid.columns * config.grid.rows;
  const bgImgUrl =
    config.theme.backgroundType === "image" && config.theme.backgroundImage
      ? assetUrl(assetMap[config.theme.backgroundImage])
      : null;

  const runningSet = new Set(
    (runningStatus?.running ?? []).map((s) => s.toLowerCase().replace(/\.exe$/i, ""))
  );
  const fgProc = (runningStatus?.foregroundProc ?? "").toLowerCase();

  const gridW =
    config.grid.columns * config.grid.cellSize +
    Math.max(0, config.grid.columns - 1) * config.grid.gap +
    PAD_X * 2;
  const gridH =
    config.grid.rows * config.grid.cellSize +
    Math.max(0, config.grid.rows - 1) * config.grid.gap +
    HEADER_H +
    FOOTER_H +
    PAD_Y * 2;
  const stageAlignRight = !shellRect && dockOnLeft;
  // Page name, then each open folder's label
  const crumbs = folderNames(currentPage, viewPath, t("folder.untitled"));
  const inFolder = viewPath.length > 0;

  return (
    <I18nProvider value={i18n}>
    <div className={`deck-stage ${stageAlignRight ? "deck-stage-right" : ""}`}>
      <div
        className={`deck-shell ${shellRect?.animate ? "deck-shell-animate" : ""}`}
        style={{
          fontFamily: `"${config.theme.fontFamily}", "Pretendard", "Segoe UI", sans-serif`,
          ...(shellRect
            ? {
                width: shellRect.width,
                height: shellRect.height,
                transform: `translate3d(${shellRect.tx}px, ${shellRect.ty}px, 0)`,
              }
            : {
                width: "auto",
                height: gridH,
              }),
          ...panelBgStyle,
        }}
      >
      {bgImgUrl && (
        <>
          <div
            className="deck-bg-image"
            style={{
              backgroundImage: `url("${bgImgUrl}")`,
              filter: `blur(${config.theme.backgroundBlur}px)`,
              opacity: config.theme.backgroundOpacity / 100,
            }}
          />
          <div
            className="deck-bg-dim"
            style={{
              backgroundColor: `rgba(0, 0, 0, ${config.theme.backgroundDim / 100})`,
            }}
          />
        </>
      )}

      {/* Top slim bar */}
      <header className={`deck-header ${config.window.locked ? "deck-header-locked" : ""}`}>
        <div
          className="drag-handle"
          data-tauri-drag-region={!config.window.locked ? true : undefined}
          onPointerDown={() => {
            if (!config.window.locked) {
              api.setNoActivate(false).catch(() => {});
              if (dragNoActivateTimerRef.current) {
                clearTimeout(dragNoActivateTimerRef.current);
              }
              dragNoActivateTimerRef.current = setTimeout(() => {
                dragNoActivateTimerRef.current = null;
                if (wantNoActivateRef.current) {
                  api.setNoActivate(true).catch(() => {});
                }
              }, 1500);
            }
          }}
        >
          <span className="brand-dot" />
          <span className="brand-title">{crumbs[crumbs.length - 1]}</span>
          {editMode && <span className="edit-pill">{t("header.editing")}</span>}
        </div>

        <div className="header-actions">
          {updateInfo?.hasUpdate && (
            <button
              type="button"
              className="update-pill"
              onClick={() => setSettingsOpen(true)}
              title={t("header.updateTitle", { version: updateInfo.latestVersion })}
            >
              {t("header.update", { version: updateInfo.latestVersion })}
            </button>
          )}
          <button
            type="button"
            className={`hdr-btn ${dockOpen ? "hdr-btn-active" : ""}`}
            onClick={() => setDockOpen((v) => !v)}
            title={t("header.dock")}
          >
            <Package size={14} />
          </button>
          {!config.window.locked && (
            <button
              type="button"
              className={`hdr-btn ${editMode ? "hdr-btn-active" : ""}`}
              onClick={() => setEditMode((v) => !v)}
              title={t("header.editMode")}
            >
              <Pencil size={14} />
            </button>
          )}
          <button
            type="button"
            className={`hdr-btn ${config.window.locked ? "hdr-btn-active" : ""}`}
            onClick={() => {
              const nextLocked = !config.window.locked;
              if (nextLocked) setEditMode(false);
              persistConfig({
                ...config,
                window: { ...config.window, locked: nextLocked },
              });
            }}
            title={t(config.window.locked ? "header.unlock" : "common.lock")}
          >
            {config.window.locked ? <Lock size={14} /> : <Unlock size={14} />}
          </button>
          <button
            type="button"
            className="hdr-btn"
            onClick={() => setSettingsOpen(true)}
            title={t("header.settings")}
          >
            <Settings size={14} />
          </button>
          <button
            type="button"
            className="hdr-btn"
            onClick={() => {
              userHiddenRef.current = true;
              api.setUserHidden(true).catch(() => {});
              getCurrentWindow().hide();
            }}
            title={t("header.hideToTray")}
          >
            <Minus size={14} />
          </button>
        </div>
      </header>

      <div className={`deck-workspace ${dockOnLeft ? "deck-workspace-dock-left" : ""}`}>
        <div
          className="deck-main-col"
          style={shellRect ? undefined : { width: gridW, flexShrink: 0, flex: "none" }}
        >
          {/* Grid */}
          <main
            className={`deck-grid ${swipeOffset === 0 ? "deck-grid-snap" : ""}`}
            style={{
              gridTemplateColumns: `repeat(${config.grid.columns}, ${config.grid.cellSize}px)`,
              gridTemplateRows: `repeat(${config.grid.rows}, ${config.grid.cellSize}px)`,
              gap: config.grid.gap,
              padding: `${PAD_Y}px ${PAD_X}px`,
              touchAction: "none",
              transform: swipeOffset !== 0 ? `translateX(${swipeOffset}px)` : undefined,
            }}
            onPointerDown={(e) => {
              if (editMode || e.button !== 0 || modalOpen) return;
              swipeRef.current = { startX: e.clientX, startY: e.clientY, swiping: false };
            }}
          >
            {Array.from({ length: totalSlots }, (_, idx) => {
              const item = viewSlots[String(idx)];
              const resolvedIcon = item?.iconPath ? assetMap[item.iconPath] : undefined;
              let procKey = "";
              if (item?.action.type === "app" && !item.action.noWindowWait) {
                procKey = (
                  item.action.procName ||
                  item.action.exe.split(/[\\/]/).pop()?.replace(/\.exe$/i, "") ||
                  ""
                ).toLowerCase();
              }
              const stockState =
                item?.action.type === "widget" &&
                item.action.kind === "stock" &&
                item.action.market &&
                item.action.symbol
                  ? stockQuotes[stockKey(item.action.market, item.action.symbol)]
                  : undefined;
              const isRunning = procKey !== "" && runningSet.has(procKey);
              const isForeground = procKey !== "" && fgProc === procKey;

              return (
                <ButtonTile
                  key={`${viewKey}:${idx}`}
                  slotIndex={idx}
                  item={item}
                  resolvedIconAbsPath={resolvedIcon}
                  theme={config.theme}
                  cellSize={config.grid.cellSize}
                  borderRadius={config.grid.borderRadius}
                  editMode={editMode}
                  locked={config.window.locked}
                  isDropHover={
                    dropHoverSlot === idx || (dragSwap !== null && dragSwap.overSlot === idx)
                  }
                  isDraggingSource={dragSwap !== null && dragSwap.fromSlot === idx}
                  isRunning={isRunning}
                  isForeground={isForeground}
                  volumeState={volumeState}
                  discordState={discordState}
                  nowPlaying={nowPlaying}
                  systemStats={systemStats}
                  stockState={stockState}
                  dataValues={
                    item?.action.type === "widget" && item.action.kind === "data" ? dataValues : undefined
                  }
                  clockText={clockText}
                  onExecute={handleExecute}
                  onVolumeStep={handleVolumeStep}
                  onEdit={handleEditSlot}
                  onContextMenu={handleOpenContextMenu}
                  onStartSlotDrag={handleStartSlotDrag}
                />
              );
            })}
          </main>

          {/* Inside a folder: back button and the path, each crumb a way up (and a drop target) */}
          {inFolder ? (
          <footer className="deck-footer deck-footer-folder">
            <button
              type="button"
              className={`folder-back ${crumbHover === viewPath.length - 1 ? "crumb-drop-hover" : ""}`}
              data-crumb-level={viewPath.length - 1}
              onClick={() => setFolderPath(viewPath.slice(0, -1))}
              title={t("footer.back")}
            >
              <ChevronLeft size={16} />
              {t("footer.back")}
            </button>
            <div className="folder-crumbs">
              {crumbs.map((name, level) =>
                level < viewPath.length ? (
                  <React.Fragment key={level}>
                    <button
                      type="button"
                      className={`folder-crumb ${crumbHover === level ? "crumb-drop-hover" : ""}`}
                      data-crumb-level={level}
                      onClick={() => setFolderPath(viewPath.slice(0, level))}
                    >
                      {name}
                    </button>
                    <span className="folder-crumb-sep">›</span>
                  </React.Fragment>
                ) : (
                  <span key={level} className="folder-crumb folder-crumb-current">
                    {name}
                  </span>
                )
              )}
            </div>
          </footer>
          ) : (
          <footer className="deck-footer">
            <button
              type="button"
              className="page-arrow"
              disabled={pageIndex <= 0}
              onClick={() => setPageIndex((i) => Math.max(0, i - 1))}
              title={t("footer.prevPage")}
            >
              <ChevronLeft size={16} />
            </button>

            <div className="page-dots">
              {config.pages.map((p, idx) => (
                <button
                  key={p.id}
                  type="button"
                  className={`page-tab ${idx === pageIndex ? "page-tab-active" : ""}`}
                  onClick={() => setPageIndex(idx)}
                >
                  {p.name}
                </button>
              ))}
            </div>

            <button
              type="button"
              className="page-arrow"
              disabled={pageIndex >= config.pages.length - 1}
              onClick={() => setPageIndex((i) => Math.min(config.pages.length - 1, i + 1))}
              title={t("footer.nextPage")}
            >
              <ChevronRight size={16} />
            </button>
          </footer>
          )}
        </div>

        {dockMounted && (
          <div className={`dock-slot ${dockExpanded ? "dock-slot-open" : ""}`}>
            <ButtonDock
              vault={config.vault ?? []}
              assetMap={assetMap}
              isVaultDropHover={vaultHover}
              onQuickInsert={handleQuickInsertFromDock}
              onRemoveFromVault={handleRemoveFromVault}
              onStartDockDrag={handleStartDockDrag}
              onClose={() => setDockOpen(false)}
              canPlace={(item) => fitsAtDepth(item, viewPath.length)}
            />
          </div>
        )}
      </div>

      {contextMenu && viewSlots[String(contextMenu.slotIndex)] && (() => {
        const ctxSlot = contextMenu.slotIndex;
        const ctxItem = viewSlots[String(ctxSlot)];
        return (
          <div
            className="tile-context-menu"
            style={{ left: contextMenu.x, top: contextMenu.y }}
            onContextMenu={(e) => e.preventDefault()}
          >
            {ctxItem.action.type !== "widget" && ctxItem.action.type !== "unsupported" && (
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() => {
                  setContextMenu(null);
                  handleExecute(ctxItem, ctxSlot);
                }}
              >
                {isFolder(ctxItem) ? (
                  <>
                    <FolderOpen size={13} /> {t("menu.openTileFolder")}
                  </>
                ) : (
                  <>
                    <Play size={13} /> {t("menu.run")}
                  </>
                )}
              </button>
            )}
            <button
              type="button"
              className="ctx-menu-item"
              onClick={() => {
                setContextMenu(null);
                setEditingSlot(ctxSlot);
              }}
            >
              <Pencil size={13} /> {t("menu.edit")}
            </button>
            <button
              type="button"
              className="ctx-menu-item"
              onClick={() => {
                setContextMenu(null);
                handleDuplicateSlot(ctxSlot);
              }}
            >
              <Copy size={13} /> {t("common.duplicate")}
            </button>
            <button
              type="button"
              className="ctx-menu-item"
              onClick={() => {
                setContextMenu(null);
                handleMoveToVault(ctxSlot);
              }}
            >
              <Package size={13} /> {t("menu.moveToVault")}
            </button>
            <div className="ctx-menu-sep" />
            <button
              type="button"
              className="ctx-menu-item ctx-menu-item-danger"
              onClick={() => {
                setContextMenu(null);
                handleDeleteSlot(ctxSlot);
              }}
            >
              <Trash2 size={13} /> {t("common.delete")}
            </button>
          </div>
        );
      })()}

      {toast && <div className="toast-pill">{toast}</div>}

      {dragSwap && (
        <div
          className="drag-ghost"
          style={{
            left: dragSwap.clientX,
            top: dragSwap.clientY,
          }}
        >
          {dragSwap.label}
        </div>
      )}

      {renderedModal && (
        <div className={`modal-layer ${modalVisible ? "modal-layer-visible" : ""}`}>
          {renderedModal.kind === "editor" ? (() => {
            // Fresh while open; while closing, what it showed last
            const shown =
              editingSlot !== null || !editorShownRef.current
                ? {
                    key: `${pageIndex}-${viewKey}-${renderedModal.slot}`,
                    item: viewSlots[String(renderedModal.slot)],
                    depth: viewPath.length,
                    targets: transferTargets(
                      config.pages,
                      { pageIndex, path: viewPath },
                      String(renderedModal.slot),
                      t("folder.untitled")
                    ),
                  }
                : editorShownRef.current;
            editorShownRef.current = shown;
            return (
              <ButtonEditorModal
                key={shown.key}
                slotIndex={renderedModal.slot}
                initialItem={shown.item}
                pages={config.pages}
                folderDepth={shown.depth}
                transferTargets={shown.targets}
                onSave={handleSaveSlot}
                onOpenFolder={handleOpenFolderFromEditor}
                onDelete={handleDeleteSlot}
                onMoveToVault={handleMoveToVault}
                onTransfer={(slotIdx, target, move, edited) =>
                  transferFromView(slotIdx, target, move, target.names[target.names.length - 1] ?? "", edited)
                }
                onClose={() => setEditingSlot(null)}
                renderPreview={(item, icon) => {
                  // Render at the real deck tile size and scale as a whole so font metrics,
                  // padding, wrapping and truncation match the real deck tile identically.
                  const scale = PREVIEW_CELL / config.grid.cellSize;
                  return (
                    <div
                      className="editor-preview-scale"
                      style={{
                        width: config.grid.cellSize,
                        height: config.grid.cellSize,
                        transform: `scale(${scale})`,
                      }}
                    >
                      <ButtonTile
                        slotIndex={-1}
                        item={item}
                        resolvedIconAbsPath={icon}
                        theme={config.theme}
                        cellSize={config.grid.cellSize}
                        borderRadius={config.grid.borderRadius}
                        editMode={false}
                        locked
                        isDropHover={false}
                        isDraggingSource={false}
                        isRunning={false}
                        isForeground={false}
                        volumeState={volumeState}
                        discordState={discordState}
                        nowPlaying={nowPlaying}
                        systemStats={systemStats}
                        stockState={
                          item.action.type === "widget" && item.action.kind === "stock" && item.action.market && item.action.symbol
                            ? stockQuotes[stockKey(item.action.market, item.action.symbol)]
                            : undefined
                        }
                        dataValues={item.action.type === "widget" && item.action.kind === "data" ? dataValues : undefined}
                        clockText={clockText}
                        onExecute={noop}
                        onVolumeStep={noop}
                        onEdit={noop}
                        onContextMenu={noop}
                        onStartSlotDrag={noop}
                      />
                    </div>
                  );
                }}
              />
            );
          })() : (
            <SettingsDrawer
              config={config}
              currentPageIndex={pageIndex}
              discordState={discordState}
              updateInfo={updateInfo}
              onUpdateInfo={setUpdateInfo}
              onChange={persistConfig}
              onSwitchPage={setPageIndex}
              onReloadFromDisk={reloadConfig}
              onClose={() => setSettingsOpen(false)}
            />
          )}
        </div>
      )}
    </div>
    </div>
    </I18nProvider>
  );
};

export default App;
