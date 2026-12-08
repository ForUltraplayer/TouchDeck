import React, { useCallback, useEffect, useRef } from "react";
import {
  AppWindow,
  ArrowRightCircle,
  Ban,
  Clock,
  Cpu,
  Folder,
  Folders,
  Globe,
  HeadphoneOff,
  Headphones,
  Keyboard,
  Layers,
  Mic,
  MicOff,
  Music,
  Pause,
  PhoneOff,
  Play,
  Plus,
  SkipBack,
  SkipForward,
  Square,
  TrendingUp,
  Volume1,
  Volume2,
  VolumeX,
} from "lucide-react";
import { assetUrl, hexToRgba } from "../api";
import { countInside } from "../deckFolder";
import { DataTileBody } from "./DataTileBody";
import { FitStatRow, FitText } from "./FitText";
import { DEFAULT_METRICS, type DataValueState } from "../dataTile";
import { useI18n, type TKey } from "../i18n";
import { resolveSysStatValueColor, resolveTitleColor, STATE_COLORS } from "../metricColor";
import { labelFitBounds, WIDGET_SUB_MIN_FONT, WIDGET_TRACK_MIN_FONT } from "../textFit";
import type {
  ButtonItem,
  DiscordState,
  NowPlayingInfo,
  StockErrorKind,
  StockQuote,
  StockTileState,
  SystemStats,
  ThemeConfig,
  VolumeState,
} from "../types";

interface Props {
  // -1 for the editor's preview: no data-slot-index, so drops and drags never land on it
  slotIndex: number;
  item?: ButtonItem;
  resolvedIconAbsPath?: string;
  theme: ThemeConfig;
  cellSize: number;
  borderRadius: number;
  editMode: boolean;
  locked: boolean;
  isDropHover: boolean;
  isDraggingSource: boolean;
  isRunning: boolean;
  isForeground: boolean;
  volumeState: VolumeState | null;
  discordState: DiscordState | null;
  nowPlaying: NowPlayingInfo | null;
  systemStats: SystemStats | null;
  stockState?: StockTileState;
  // Data tiles only: backend values keyed by dataKey(url, pointer)
  dataValues?: Record<string, DataValueState>;
  clockText: { time: string; date: string };
  // slotIndex lets a folder tile open itself
  onExecute: (item: ButtonItem, slotIndex: number) => void;
  onVolumeStep: (command: "up" | "down", step: number) => void;
  onEdit: (slotIndex: number) => void;
  onContextMenu: (slotIndex: number, e: React.MouseEvent) => void;
  onStartSlotDrag: (slotIndex: number, e: React.PointerEvent) => void;
}

const STOCK_ERROR_KEYS: Record<StockErrorKind, TKey> = {
  not_found: "tile.stockNotFound",
  network: "tile.stockNetwork",
  api: "tile.stockApi",
  format: "tile.stockFormat",
};

// Korean market convention: up is red, down is blue
const SESSION_KEYS: Record<NonNullable<StockQuote["session"]>, TKey> = {
  overnight: "tile.sessionOvernight",
  pre: "tile.sessionPre",
  after: "tile.sessionAfter",
  extended: "tile.sessionExtended",
};

const STOCK_UP = "#F87171";
const STOCK_DOWN = "#60A5FA";

function renderFallbackIcon(
  item: ButtonItem,
  volumeState: VolumeState | null,
  discordState: DiscordState | null,
  nowPlaying: NowPlayingInfo | null,
  size: number
) {
  const act = item.action;
  switch (act.type) {
    case "folder":
      return <Folder size={size} strokeWidth={1.8} color="#F7C948" />;
    // Not the Explorer folder above: a stack of tiles in a different color
    case "deck_folder":
      return <Folders size={size} strokeWidth={1.8} className="deck-folder-icon" />;
    case "url":
      return <Globe size={size} strokeWidth={1.8} color="#60A5FA" />;
    case "volume":
      if (act.target === "mic") {
        return volumeState?.micMuted ? (
          <MicOff size={size} strokeWidth={2} color="#F87171" />
        ) : (
          <Mic size={size} strokeWidth={1.8} color="#38BDF8" />
        );
      }
      if (act.command === "mute") {
        return volumeState?.muted ? (
          <VolumeX size={size} strokeWidth={2} color="#F87171" />
        ) : (
          <Volume2 size={size} strokeWidth={1.8} color="#34D399" />
        );
      }
      if (act.command === "down") {
        return <Volume1 size={size} strokeWidth={1.8} color="#A7F3D0" />;
      }
      return <Volume2 size={size} strokeWidth={1.8} color="#34D399" />;
    case "audio_device":
      return <Headphones size={size} strokeWidth={1.8} color="#38BDF8" />;
    case "discord":
      if (act.command === "mute") {
        return discordState?.muted ? (
          <MicOff size={size} strokeWidth={2} color="#F87171" />
        ) : (
          <Mic size={size} strokeWidth={1.8} color={discordState?.authenticated ? "#818CF8" : "#64748B"} />
        );
      }
      if (act.command === "deaf") {
        return discordState?.deaf ? (
          <HeadphoneOff size={size} strokeWidth={2} color="#F87171" />
        ) : (
          <Headphones size={size} strokeWidth={1.8} color={discordState?.authenticated ? "#818CF8" : "#64748B"} />
        );
      }
      return <PhoneOff size={size} strokeWidth={1.8} color={discordState?.inVoice ? "#F87171" : "#64748B"} />;
    case "media":
      if (act.command === "next") return <SkipForward size={size} strokeWidth={1.8} color="#E2E8F0" />;
      if (act.command === "prev") return <SkipBack size={size} strokeWidth={1.8} color="#E2E8F0" />;
      if (act.command === "stop") return <Square size={size} strokeWidth={1.8} color="#F87171" />;
      if (nowPlaying?.playing) {
        return <Pause size={size * 0.85} strokeWidth={2} color="#34D399" />;
      }
      return (
        <span style={{ display: "inline-flex", alignItems: "center", gap: 2 }}>
          <Play size={size * 0.72} strokeWidth={2} color="#A78BFA" />
          <Pause size={size * 0.65} strokeWidth={2} color="#A78BFA" />
        </span>
      );
    case "hotkey":
      return <Keyboard size={size} strokeWidth={1.8} color="#FBBF24" />;
    case "page":
      return <ArrowRightCircle size={size} strokeWidth={1.8} color="#38BDF8" />;
    case "multi":
      return <Layers size={size} strokeWidth={1.8} color="#F472B6" />;
    case "unsupported":
      return <Ban size={size * 0.8} strokeWidth={1.8} color="#64748B" />;
    case "widget":
      if (act.kind === "clock") return <Clock size={size * 0.8} strokeWidth={1.8} color="#38BDF8" />;
      if (act.kind === "sys_stats" || act.kind === "data") return <Cpu size={size * 0.8} strokeWidth={1.8} color="#34D399" />;
      if (act.kind === "stock") return <TrendingUp size={size * 0.8} strokeWidth={1.8} color={STOCK_UP} />;
      return <Music size={size * 0.8} strokeWidth={1.8} color="#A78BFA" />;
    default:
      return <AppWindow size={size} strokeWidth={1.8} color="#CBD5E1" />;
  }
}

export const ButtonTile: React.FC<Props> = React.memo(({
  slotIndex,
  item,
  resolvedIconAbsPath,
  theme,
  cellSize,
  borderRadius,
  editMode,
  locked,
  isDropHover,
  isDraggingSource,
  isRunning,
  isForeground,
  volumeState,
  discordState,
  nowPlaying,
  systemStats,
  stockState,
  dataValues,
  clockText,
  onExecute,
  onVolumeStep,
  onEdit,
  onContextMenu,
  onStartSlotDrag,
}) => {
  const { t, language } = useI18n();
  const volHoldRef = useRef<{
    holdTimer: number | null;
    repeatTimer: number | null;
    startX: number;
    startY: number;
  } | null>(null);
  const suppressClickRef = useRef(false);

  const clearVolHold = useCallback(() => {
    const h = volHoldRef.current;
    if (!h) return;
    if (h.holdTimer !== null) window.clearTimeout(h.holdTimer);
    if (h.repeatTimer !== null) window.clearInterval(h.repeatTimer);
    volHoldRef.current = null;
  }, []);

  useEffect(() => clearVolHold, [clearVolHold]);

  const iconSrc = assetUrl(resolvedIconAbsPath);
  const iconBoxSize = Math.round(cellSize * 0.48);

  if (!item) {
    return (
      <button
        type="button"
        data-slot-index={slotIndex >= 0 ? slotIndex : undefined}
        className={`tile tile-empty ${editMode ? "tile-empty-edit" : ""} ${
          isDropHover ? "tile-drop-hover" : ""
        }`}
        style={{
          width: cellSize,
          height: cellSize,
          borderRadius,
          touchAction: "none",
        }}
        onClick={() => {
          if (editMode || !locked) onEdit(slotIndex);
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          onEdit(slotIndex);
        }}
        title={t("tile.emptyTitle")}
      >
        <Plus size={20} className="empty-plus" />
      </button>
    );
  }

  const buttonStyle = theme.buttonStyle ?? "solid";
  const hasCustomBg = item.bgColor !== null || item.bgOpacity !== null;
  const tileStyle: React.CSSProperties = {
    width: cellSize,
    height: cellSize,
    borderRadius,
    touchAction: "none",
  };
  if (hasCustomBg || buttonStyle === "solid") {
    tileStyle.backgroundColor = hexToRgba(
      item.bgColor || theme.defaultButtonColor,
      item.bgOpacity ?? theme.defaultButtonOpacity
    );
  }

  const effectiveFontSize =
    theme.autoFontSize !== false
      ? Math.max(10, Math.min(18, Math.round(cellSize * 0.105)))
      : item.fontSize || 13;

  const isWidget = item.action.type === "widget";
  const hasMiniTitle = item.action.type === "media" && item.action.command === "play_pause" && Boolean(nowPlaying);
  const hasFolderCount = item.action.type === "deck_folder";
  const labelBounds = labelFitBounds(effectiveFontSize, cellSize, { hasMiniTitle, hasFolderCount });
  const isSysVol = item.action.type === "volume" && item.action.target !== "mic";
  const volCommand =
    isSysVol && item.action.type === "volume" && (item.action.command === "up" || item.action.command === "down")
      ? item.action.command
      : null;

  return (
    <button
      type="button"
      data-slot-index={slotIndex >= 0 ? slotIndex : undefined}
      className={`tile tile-filled tile-style-${hasCustomBg ? "solid" : buttonStyle} ${
        hasMiniTitle ? "tile-has-mini-title" : ""
      } ${hasFolderCount ? "tile-has-folder-count" : ""} ${
        editMode ? "tile-edit-wiggle" : ""
      } ${isDropHover ? "tile-drop-hover" : ""} ${isDraggingSource ? "tile-dragging-src" : ""}`}
      style={tileStyle}
      onWheel={(e) => {
        if (editMode || !isSysVol || e.deltaY === 0) return;
        e.stopPropagation();
        onVolumeStep(e.deltaY < 0 ? "up" : "down", 2);
      }}
      onPointerDown={(e) => {
        suppressClickRef.current = false;
        if (editMode && e.button === 0) {
          onStartSlotDrag(slotIndex, e);
          return;
        }
        if (!editMode && volCommand && e.button === 0) {
          clearVolHold();
          const startX = e.clientX;
          const startY = e.clientY;
          const holdTimer = window.setTimeout(() => {
            if (!volHoldRef.current) return;
            suppressClickRef.current = true;
            onVolumeStep(volCommand, 2);
            volHoldRef.current.repeatTimer = window.setInterval(() => {
              onVolumeStep(volCommand, 2);
            }, 75);
          }, 320);
          volHoldRef.current = { holdTimer, repeatTimer: null, startX, startY };
        }
      }}
      onPointerMove={(e) => {
        const h = volHoldRef.current;
        if (h && Math.hypot(e.clientX - h.startX, e.clientY - h.startY) > 10) {
          clearVolHold();
        }
      }}
      onPointerUp={clearVolHold}
      onPointerCancel={clearVolHold}
      onPointerLeave={clearVolHold}
      onClick={() => {
        if (suppressClickRef.current) {
          suppressClickRef.current = false;
          return;
        }
        if (!editMode) {
          onExecute(item, slotIndex);
        }
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onContextMenu(slotIndex, e);
      }}
      title={
        item.action.type === "media" && nowPlaying
          ? `${item.label} — ${nowPlaying.title}${nowPlaying.artist ? ` (${nowPlaying.artist})` : ""}`
          : stockState?.error?.message
          ? `${item.label} — ${stockState.error.message}`
          : item.action.type === "unsupported"
          ? `${item.label} — ${t("tile.unsupported")}`
          : item.label
      }
    >
      {item.accentColor && (
        <span
          className="tile-accent-bar"
          style={{ backgroundColor: item.accentColor }}
        />
      )}

      {item.action.type === "app" && isRunning && (
        <span
          className={`running-dot ${isForeground ? "running-dot-fg" : ""}`}
          title={t(isForeground ? "tile.foreground" : "tile.running")}
        />
      )}

      {item.badge && <span className="corner-badge">{item.badge}</span>}

      {item.action.type === "unsupported" && (
        <span className="vol-badge tile-unsupported-badge">{t("tile.unsupportedBadge")}</span>
      )}

      {item.action.type === "volume" && volumeState && (
        item.action.target === "mic" ? (
          <span className={`vol-badge ${volumeState.micMuted ? "vol-muted" : ""}`}>
            {volumeState.micMuted ? "MIC OFF" : "MIC ON"}
          </span>
        ) : (
          <span className={`vol-badge ${volumeState.muted ? "vol-muted" : ""}`}>
            {volumeState.muted ? "MUTE" : `${volumeState.level}%`}
          </span>
        )
      )}

      {item.action.type === "discord" && (
        !discordState?.authenticated ? (
          <span className="vol-badge dc-offline">{t("tile.dcOffline")}</span>
        ) : item.action.command === "mute" ? (
          <span className={`vol-badge ${discordState.muted ? "vol-muted" : "dc-on"}`}>
            {discordState.muted ? "DC MUTE" : "DC ON"}
          </span>
        ) : item.action.command === "deaf" ? (
          <span className={`vol-badge ${discordState.deaf ? "vol-muted" : "dc-on"}`}>
            {discordState.deaf ? "DEAF" : "HEAR"}
          </span>
        ) : discordState.inVoice ? (
          <span className="vol-badge dc-on">VOICE</span>
        ) : null
      )}

      {isWidget && item.action.type === "widget" ? (
        <div className={`widget-box ${cellSize < 96 ? "widget-box-compact" : ""}`}>
          {item.action.kind === "clock" && (
            <>
              <FitText
                as="div"
                className="widget-main"
                text={clockText.time}
                baseSize={Math.round(cellSize * 0.2)}
                minSize={12}
                fitKey={cellSize}
              />
              <FitText
                as="div"
                className="widget-sub"
                text={clockText.date}
                baseSize={10.5}
                minSize={WIDGET_SUB_MIN_FONT}
                fitKey={cellSize}
              />
            </>
          )}
          {item.action.kind === "sys_stats" && (() => {
            const metrics =
              item.action.metrics && item.action.metrics.length > 0
                ? item.action.metrics
                : DEFAULT_METRICS;
            const titleColor = resolveTitleColor(item.textColor);

            const rows = metrics.slice(0, 4).map((m) => {
              switch (m) {
                case "cpu_pct":
                  return {
                    k: "CPU",
                    v: systemStats ? `${systemStats.cpuPercent}%` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.cpuPercent),
                  };
                case "cpu_clk":
                  return {
                    k: "C.CLK",
                    v:
                      systemStats?.cpuClockMhz != null
                        ? `${(systemStats.cpuClockMhz / 1000).toFixed(2)}G`
                        : "--",
                    c: resolveSysStatValueColor(m, systemStats?.cpuClockMhz),
                  };
                // Read by data tiles from 0.3.6; an old selection points there.
                case "cpu_temp":
                  return { k: "C.TMP", v: t("tile.cpuTempMoved"), c: STATE_COLORS.unavailable };
                case "ram_pct":
                  return {
                    k: "RAM",
                    v: systemStats ? `${systemStats.memPercent}%` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.memPercent),
                  };
                case "gpu_pct":
                  return {
                    k: "GPU",
                    v: systemStats?.gpuPercent != null ? `${systemStats.gpuPercent}%` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.gpuPercent),
                  };
                case "gpu_temp":
                  return {
                    k: "G.TMP",
                    v: systemStats?.gpuTempC != null ? `${systemStats.gpuTempC}°C` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.gpuTempC),
                  };
                case "gpu_clk":
                  return {
                    k: "G.CLK",
                    v: systemStats?.gpuClockMhz != null ? `${systemStats.gpuClockMhz}M` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.gpuClockMhz),
                  };
                case "vram_pct":
                  return {
                    k: "VRAM",
                    v: systemStats?.vramPercent != null ? `${systemStats.vramPercent}%` : "--",
                    c: resolveSysStatValueColor(m, systemStats?.vramPercent),
                  };
                default:
                  return { k: m, v: "--", c: STATE_COLORS.unavailable };
              }
            });

            const dense = rows.length >= 3;
            return (
              <div className={`widget-stats-list ${dense ? "widget-stats-dense" : ""}`}>
                {rows.map((r, i) => (
                  <FitStatRow
                    key={i}
                    label={r.k}
                    value={r.v}
                    valueKey={r.v}
                    titleColor={titleColor}
                    valueColor={r.c}
                    rowCount={rows.length}
                    fitKey={cellSize}
                  />
                ))}
              </div>
            );
          })()}
          {item.action.kind === "stock" && (() => {
            const quote = stockState?.quote ?? null;
            const error = stockState?.error ?? null;
            const dir = quote ? Math.sign(quote.change) : 0;
            const fmt = (v: number, decimals: number) =>
              v.toLocaleString(language, {
                minimumFractionDigits: Math.min(2, decimals),
                maximumFractionDigits: decimals,
              });
            const fetched = quote
              ? new Date(quote.fetchedAt).toLocaleTimeString(language, {
                  hour: "2-digit",
                  minute: "2-digit",
                })
              : null;
            const status = error ? t(STOCK_ERROR_KEYS[error.kind]) : fetched ? null : t("tile.stockLoading");
            // Stocks show no unit as before; exchange rates and crypto are in won, indices and index
            // futures in points, oil in dollars per barrel.
            const market = item.action.market;
            const unit =
              market === "fx" || market === "crypto"
                ? t("tile.unitWon")
                : market === "kidx" || market === "kfut" || market === "uidx" || market === "ufut"
                  ? "pt"
                  : market === "energy"
                    ? "$/bbl"
                    : null;
            const delay = quote && quote.delayMinutes > 0 ? t("tile.delayed", { n: quote.delayMinutes }) : null;
            const session = quote?.session ? t(SESSION_KEYS[quote.session]) : null;
            const priceText = quote ? fmt(quote.price, quote.decimals) : "--";
            const trackText = quote?.name ?? item.action.symbol ?? "--";
            const changeText = quote
              ? `${dir > 0 ? "▲" : dir < 0 ? "▼" : "-"} ${fmt(Math.abs(quote.change), quote.decimals)} (${
                  quote.changePct > 0 ? "+" : ""
                }${quote.changePct.toFixed(2)}%)`
              : "";
            const subText = [fetched, session, delay, status].filter(Boolean).join(" · ");
            return (
              <>
                <FitText
                  as="div"
                  className="widget-track"
                  text={trackText}
                  baseSize={11}
                  minSize={WIDGET_TRACK_MIN_FONT}
                  allowWrap={cellSize >= 96}
                  fitKey={cellSize}
                />
                <FitText
                  as="div"
                  className="widget-main"
                  text={`${priceText}${quote && unit ? ` ${unit}` : ""}`}
                  baseSize={Math.round(cellSize * 0.16)}
                  minSize={10}
                  style={{
                    color: quote ? undefined : "#94A3B8",
                    whiteSpace: "nowrap",
                  }}
                  fitKey={cellSize}
                >
                  {priceText}
                  {quote && unit && <span className="widget-stock-unit">{unit}</span>}
                </FitText>
                {quote && (
                  <FitText
                    as="div"
                    className="widget-stock-change"
                    text={changeText}
                    baseSize={11}
                    minSize={WIDGET_SUB_MIN_FONT}
                    style={{ color: dir > 0 ? STOCK_UP : dir < 0 ? STOCK_DOWN : "#CBD5E1" }}
                    fitKey={cellSize}
                  />
                )}
                <FitText
                  as="div"
                  className={`widget-sub ${error ? "widget-stock-error" : ""}`}
                  text={subText}
                  baseSize={10.5}
                  minSize={WIDGET_SUB_MIN_FONT}
                  fitKey={cellSize}
                />
              </>
            );
          })()}
          {item.action.kind === "data" && (
            <DataTileBody action={item.action} values={dataValues} cellSize={cellSize} />
          )}
          {item.action.kind === "now_playing" && (
            <>
              <Music size={Math.round(cellSize * 0.22)} color={nowPlaying?.playing ? "#34D399" : "#94A3B8"} />
              <FitText
                as="div"
                className="widget-track"
                text={nowPlaying ? nowPlaying.title : t("tile.noTrack")}
                baseSize={11}
                minSize={WIDGET_TRACK_MIN_FONT}
                allowWrap
                fitKey={cellSize}
              />
              {nowPlaying?.artist && (
                <FitText
                  as="div"
                  className="widget-sub"
                  text={nowPlaying.artist}
                  baseSize={10.5}
                  minSize={WIDGET_SUB_MIN_FONT}
                  fitKey={cellSize}
                />
              )}
            </>
          )}
        </div>
      ) : (
        <>
          <div className="tile-icon-wrap" style={{ height: iconBoxSize }}>
            {iconSrc ? (
              <img
                src={iconSrc}
                alt={item.label}
                className="tile-icon-img"
                style={{
                  width: iconBoxSize,
                  height: iconBoxSize,
                  borderRadius: theme.iconRounded !== false ? Math.round(iconBoxSize * 0.22) : 0,
                }}
                draggable={false}
              />
            ) : (
              renderFallbackIcon(item, volumeState, discordState, nowPlaying, Math.round(iconBoxSize * 0.72))
            )}
          </div>

          {item.showLabel && (
            <FitText
              className="tile-label"
              wrapClassName="tile-label-wrap"
              text={item.label}
              baseSize={labelBounds.baseSize}
              minSize={labelBounds.minSize}
              allowWrap={labelBounds.allowWrap}
              style={{ color: item.textColor || "#FFFFFF" }}
              fitKey={cellSize}
            />
          )}

          {item.action.type === "deck_folder" && (() => {
            const inside = countInside(item);
            return (
              <span className="tile-folder-count" title={t("tile.folderCount", { n: inside })}>
                {inside}
              </span>
            );
          })()}

          {item.action.type === "media" && item.action.command === "play_pause" && nowPlaying && (
            <span className="media-mini-title">{nowPlaying.title}</span>
          )}
        </>
      )}
    </button>
  );
});
