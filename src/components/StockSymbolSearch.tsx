// @file StockSymbolSearch.tsx
// @brief Symbol picker for stock tiles: name/ticker search through the backend and a fixed list of
//        indices, futures, exchange rates, oil and crypto.

import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import { useI18n, type TKey } from "../i18n";
import type { StockErrorKind, StockMarket, StockSearchHit } from "../types";
import { onSearchKeyDown } from "./stockSearchKey";

const DEBOUNCE_MS = 300;
const MIN_QUERY_CHARS = 2;

// Same set the backend accepts for these markets (stock.rs FIXED_SYMBOLS).
export const FIXED_STOCK_SYMBOLS: { market: StockMarket; symbol: string; labelKey: TKey }[] = [
  { market: "kidx", symbol: "KOSPI", labelKey: "stockSym.kospi" },
  { market: "kidx", symbol: "KOSDAQ", labelKey: "stockSym.kosdaq" },
  { market: "kfut", symbol: "FUT", labelKey: "stockSym.kospi200Fut" },
  { market: "uidx", symbol: "IXIC", labelKey: "stockSym.nasdaqComposite" },
  { market: "uidx", symbol: "INX", labelKey: "stockSym.sp500" },
  { market: "uidx", symbol: "DJI", labelKey: "stockSym.dowJones" },
  { market: "fx", symbol: "USDKRW", labelKey: "stockSym.usdKrw" },
  { market: "fx", symbol: "JPYKRW", labelKey: "stockSym.jpyKrw" },
  { market: "ufut", symbol: "NQ", labelKey: "stockSym.nasdaq100Fut" },
  { market: "energy", symbol: "CL", labelKey: "stockSym.wti" },
  { market: "crypto", symbol: "BTC", labelKey: "stockSym.btc" },
  { market: "crypto", symbol: "ETH", labelKey: "stockSym.eth" },
];

export const isFixedMarket = (market: StockMarket) =>
  FIXED_STOCK_SYMBOLS.some((f) => f.market === market);

export const MARKET_LABEL_KEYS: Record<StockMarket, TKey> = {
  krx: "editor.stockKrx",
  nas: "editor.stockNas",
  nys: "editor.stockNys",
  ams: "editor.stockAms",
  kidx: "editor.stockKidx",
  kfut: "editor.stockKfut",
  uidx: "editor.stockUidx",
  fx: "editor.stockFx",
  ufut: "editor.stockUfut",
  energy: "editor.stockEnergy",
  crypto: "editor.stockCrypto",
};

const ERROR_KEYS: Record<StockErrorKind, TKey> = {
  not_found: "tile.stockNotFound",
  network: "tile.stockNetwork",
  api: "tile.stockApi",
  format: "tile.stockFormat",
};

interface Props {
  onPick: (market: StockMarket, symbol: string) => void;
}

export default function StockSymbolSearch({ onPick }: Props) {
  const { t } = useI18n();
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<StockSearchHit[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<StockErrorKind | null>(null);
  // Highlighted result: the one Enter picks.
  const [active, setActive] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  // Responses that arrive after a newer keystroke are dropped.
  const seqRef = useRef(0);

  useEffect(() => {
    const q = query.trim();
    const seq = ++seqRef.current;
    setError(null);
    if (Array.from(q).length < MIN_QUERY_CHARS) {
      setHits(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    const timer = window.setTimeout(() => {
      api
        .searchStocks(q)
        .then((result) => {
          if (seq !== seqRef.current) return;
          setHits(result);
          setActive(0);
        })
        .catch((kind: StockErrorKind) => {
          if (seq !== seqRef.current) return;
          // The previous query's results would otherwise stay under the error and take a click or Enter.
          setHits(null);
          setError(ERROR_KEYS[kind] ? kind : "network");
        })
        .finally(() => {
          if (seq === seqRef.current) setLoading(false);
        });
    }, DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [query]);

  const pick = (market: StockMarket, symbol: string) => {
    onPick(market, symbol);
    setQuery("");
  };

  const shown = loading ? null : hits;

  // Arrow keys only; following the pointer this way would scroll the list under it.
  const moveActive = (index: number) => {
    setActive(index);
    listRef.current?.children[index]?.scrollIntoView({ block: "nearest" });
  };

  const status = loading
    ? t("editor.stockSearching")
    : error
      ? t(ERROR_KEYS[error])
      : hits && hits.length === 0
        ? t("editor.stockNoResults")
        : shown && shown.length > 0
          ? t("editor.stockSearchPickHint")
          : null;

  return (
    <>
      <div className="field-row two-col">
        <div>
          <label>{t("editor.stockSearch")}</label>
          <input
            type="text"
            value={query}
            placeholder={t("editor.stockSearchPlaceholder")}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) =>
              onSearchKeyDown(e, shown, active, { move: moveActive, pick: (h) => pick(h.market, h.symbol) })
            }
          />
        </div>
        <div>
          <label>{t("editor.stockFixedPick")}</label>
          <select
            value=""
            onChange={(e) => {
              const f = FIXED_STOCK_SYMBOLS[Number(e.target.value)];
              if (f) pick(f.market, f.symbol);
            }}
          >
            <option value="">{t("editor.stockFixedPlaceholder")}</option>
            {FIXED_STOCK_SYMBOLS.map((f, i) => (
              <option key={`${f.market}:${f.symbol}`} value={i}>
                {t(f.labelKey)}
              </option>
            ))}
          </select>
        </div>
      </div>
      {status && <div className="hint-text">{status}</div>}
      {shown && shown.length > 0 && (
        <div className="stock-search-results" ref={listRef}>
          {shown.map((h, i) => (
            <button
              key={`${h.market}:${h.symbol}`}
              type="button"
              className={`stock-search-hit${i === active ? " stock-search-hit-active" : ""}`}
              onMouseEnter={() => setActive(i)}
              onClick={() => pick(h.market, h.symbol)}
            >
              <span className="stock-search-name">{h.name}</span>
              <span className="stock-search-meta">
                {h.symbol} · {t(MARKET_LABEL_KEYS[h.market])}
              </span>
            </button>
          ))}
        </div>
      )}
    </>
  );
}
