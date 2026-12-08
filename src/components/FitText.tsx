/**
 * @file FitText.tsx
 * @brief Tile text fitting components built on the pure solver in textFit.ts. Uses unscaled
 *        layout widths (clientWidth / scrollWidth) so the scaled editor preview computes the exact
 *        same font size, line wrap and ellipsis as the real deck tile, and shares one module-level
 *        ResizeObserver watching the fixed-size .tile ancestor to avoid polling/sibling cascades.
 */
import React, { useEffect, useLayoutEffect, useRef } from "react";
import { canWrapStackedStatLabel, FIT_STEP, shouldStackStatRow, solveTextFit, STAT_MIN_FONT } from "../textFit";

// Single shared ResizeObserver across all tiles/rows (avoids hundreds of RO instances on large decks).
const resizeListeners = new WeakMap<Element, Set<() => void>>();
let sharedResizeObserver: ResizeObserver | null = null;

function observeResize(el: Element, cb: () => void): () => void {
  if (!sharedResizeObserver) {
    sharedResizeObserver = new ResizeObserver((entries) => {
      entries.forEach((entry) => {
        resizeListeners.get(entry.target)?.forEach((fn) => fn());
      });
    });
  }
  let set = resizeListeners.get(el);
  if (!set) {
    set = new Set();
    resizeListeners.set(el, set);
    sharedResizeObserver.observe(el);
  }
  set.add(cb);
  return () => {
    const cur = resizeListeners.get(el);
    if (!cur) return;
    cur.delete(cb);
    if (cur.size === 0) {
      resizeListeners.delete(el);
      sharedResizeObserver?.unobserve(el);
    }
  };
}

interface FitTextProps {
  text: string;
  baseSize: number;
  minSize: number;
  allowWrap?: boolean;
  className?: string;
  wrapClassName?: string;
  style?: React.CSSProperties;
  as?: "span" | "div";
  // Extra dependencies (e.g. cellSize) that change available width or typography
  fitKey?: string | number;
  children?: React.ReactNode;
}

export const FitText: React.FC<FitTextProps> = ({
  text,
  baseSize,
  minSize,
  allowWrap = false,
  className = "",
  wrapClassName = "fit-text-wrap",
  style,
  as = "span",
  fitKey,
  children,
}) => {
  const ref = useRef<HTMLElement>(null);
  const lastWidthRef = useRef(-1);
  const inlineWhiteSpace = style?.whiteSpace;
  const fitRef = useRef<(force: boolean) => void>(() => {});

  fitRef.current = (force: boolean) => {
    const el = ref.current;
    if (!el) return;
    const width = el.clientWidth;
    if (width <= 0) return;
    if (!force && width === lastWidthRef.current) return;
    lastWidthRef.current = width;

    el.classList.remove(wrapClassName);
    el.style.whiteSpace = "nowrap";
    el.style.fontSize = `${baseSize}px`;
    const res = solveTextFit({ baseSize, minSize, step: FIT_STEP, allowWrap }, (sz) => {
      el.style.fontSize = `${sz}px`;
      return el.scrollWidth <= el.clientWidth + 0.5;
    });
    el.style.fontSize = `${res.fontSize}px`;
    el.style.whiteSpace = inlineWhiteSpace ?? "";
    el.classList.toggle(wrapClassName, res.wrapped);
  };

  useLayoutEffect(() => {
    fitRef.current(true);
  }, [text, baseSize, minSize, allowWrap, wrapClassName, className, inlineWhiteSpace, fitKey]);

  // Subscribe once to the fixed-size .tile container so value updates never re-attach ResizeObserver.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const target = el.closest(".tile") ?? el.parentElement ?? el;
    return observeResize(target, () => fitRef.current(false));
  }, []);

  const Tag = as;
  return (
    <Tag
      ref={ref as React.RefObject<HTMLDivElement & HTMLSpanElement>}
      className={className}
      style={{ ...style, fontSize: baseSize }}
    >
      {children ?? text}
    </Tag>
  );
};

interface FitStatRowProps {
  label: string;
  value: React.ReactNode;
  valueKey: string;
  titleColor: string;
  valueColor: string;
  rowCount: number;
  title?: string;
  auth?: boolean;
  fitKey?: string | number;
}

export const FitStatRow: React.FC<FitStatRowProps> = ({
  label,
  value,
  valueKey,
  titleColor,
  valueColor,
  rowCount,
  title,
  auth = false,
  fitKey,
}) => {
  const rowRef = useRef<HTMLDivElement>(null);
  const labelRef = useRef<HTMLSpanElement>(null);
  const valRef = useRef<HTMLSpanElement>(null);
  const lastSizeRef = useRef<{ width: number; boxH: number }>({ width: -1, boxH: -1 });
  const dense = rowCount >= 3;
  const baseSize = dense ? 10.5 : 12;
  const fitRef = useRef<(force: boolean) => void>(() => {});

  fitRef.current = (force: boolean) => {
    const rowEl = rowRef.current;
    const labelEl = labelRef.current;
    const valEl = valRef.current;
    if (!rowEl || !labelEl || !valEl) return;

    const width = rowEl.clientWidth;
    const boxH = rowEl.closest(".widget-box")?.clientHeight ?? 0;
    if (width <= 0) return;
    if (!force && width === lastSizeRef.current.width && boxH === lastSizeRef.current.boxH) return;
    lastSizeRef.current = { width, boxH };

    rowEl.classList.remove("widget-stat-row-stacked");
    labelEl.classList.remove("widget-k-wrap");
    rowEl.style.fontSize = `${baseSize}px`;

    const allowStack = shouldStackStatRow(rowCount, false, auth);
    const res = solveTextFit(
      { baseSize, minSize: STAT_MIN_FONT, step: FIT_STEP, allowWrap: allowStack },
      (sz) => {
        rowEl.style.fontSize = `${sz}px`;
        if (auth) {
          // Keep both the label and the login word visible if shrinking makes them fit;
          // if still tight at minSize, .widget-v-auth shrinks to the key icon first.
          return (
            labelEl.scrollWidth <= labelEl.clientWidth + 0.5 &&
            valEl.scrollHeight <= valEl.clientHeight + 0.5
          );
        }
        return (
          labelEl.scrollWidth <= labelEl.clientWidth &&
          valEl.scrollWidth <= valEl.clientWidth &&
          rowEl.scrollWidth <= rowEl.clientWidth &&
          labelEl.scrollWidth + valEl.scrollWidth + 5 <= rowEl.clientWidth
        );
      },
    );

    if (res.wrapped) {
      rowEl.classList.add("widget-stat-row-stacked");
      const canWrapLabel = canWrapStackedStatLabel(rowCount, boxH);
      const stackBase = Math.min(baseSize, 11);
      const stacked = solveTextFit(
        { baseSize: stackBase, minSize: STAT_MIN_FONT, step: FIT_STEP, allowWrap: canWrapLabel },
        (sz) => {
          rowEl.style.fontSize = `${sz}px`;
          return (
            labelEl.scrollWidth <= labelEl.clientWidth + 0.5 &&
            valEl.scrollWidth <= valEl.clientWidth + 0.5
          );
        },
      );
      rowEl.style.fontSize = `${stacked.fontSize}px`;
      labelEl.classList.toggle("widget-k-wrap", stacked.wrapped);
    } else {
      rowEl.style.fontSize = `${res.fontSize}px`;
    }
  };

  useLayoutEffect(() => {
    fitRef.current(true);
  }, [label, valueKey, rowCount, baseSize, auth, fitKey]);

  // Observe the fixed-size .tile ancestor (not the height:auto list) so sibling row changes never cascade.
  useEffect(() => {
    const rowEl = rowRef.current;
    if (!rowEl) return;
    const target = rowEl.closest(".tile") ?? rowEl.parentElement ?? rowEl;
    return observeResize(target, () => fitRef.current(false));
  }, []);

  return (
    <div ref={rowRef} className={`widget-stat-row ${auth ? "widget-stat-auth" : ""}`} title={title}>
      <span ref={labelRef} className="widget-k" style={{ color: titleColor }}>
        {label}
      </span>
      <span ref={valRef} className={`widget-v ${auth ? "widget-v-auth" : ""}`} style={{ color: valueColor }}>
        {value}
      </span>
    </div>
  );
};
