/**
 * @file textFit.ts
 * @brief Pure font-size and line-wrap solver for tile text: shrinks font size down to a readable
 *        minimum before wrapping to two lines where layout allows, falling back to CSS ellipsis.
 */

export const LABEL_MIN_FONT = 9;
export const STAT_MIN_FONT = 8.5;
export const WIDGET_TRACK_MIN_FONT = 9;
export const WIDGET_SUB_MIN_FONT = 8.5;
export const FIT_STEP = 0.5;

export interface FitBounds {
  baseSize: number;
  minSize: number;
  step?: number;
  allowWrap: boolean;
}

export interface FitResult {
  fontSize: number;
  wrapped: boolean;
}

// Readable minimum for a given base font size, rounded to 0.5px and never exceeding baseSize.
export function minFontForBase(baseSize: number, floor: number): number {
  const scaled = Math.round(baseSize * 0.72 * 2) / 2;
  return Math.min(baseSize, Math.max(floor, scaled));
}

// Bounds for a standard button tile label (.tile-label), accounting for remaining vertical space
// under the icon (0.48 * cellSize) and any bottom overlay (media mini title or folder count badge).
// Prevents large manual font sizes (20-28px) from clipping vertically on small tiles (e.g. 76px).
export function labelFitBounds(
  requestedBase: number,
  cellSize: number,
  options: { hasMiniTitle?: boolean; hasFolderCount?: boolean } = {},
): FitBounds {
  const iconH = Math.round(cellSize * 0.48);
  const bottomReserve = options.hasMiniTitle ? 13 : options.hasFolderCount ? 14 : 0;
  // Padding (6px top + 6px bottom) + gap (4px) = 16px when compact/wrapped
  const availH = Math.max(12, cellSize - iconH - 16 - bottomReserve);
  const lineHeight = 1.15;
  const maxOneLine = Math.max(LABEL_MIN_FONT, Math.floor((availH / lineHeight) * 2) / 2);
  const maxTwoLine = Math.floor((availH / (2 * lineHeight)) * 2) / 2;
  const baseSize = Math.min(requestedBase, maxOneLine);
  const allowWrap = !options.hasMiniTitle && maxTwoLine >= LABEL_MIN_FONT;
  const scaledMin = minFontForBase(baseSize, LABEL_MIN_FONT);
  const minSize = allowWrap ? Math.min(scaledMin, maxTwoLine) : scaledMin;
  return { baseSize, minSize, step: FIT_STEP, allowWrap };
}

// Finds the largest font size in [minSize, baseSize] (in `step` increments) where `fitsSingleLine`
// returns true. When even `minSize` overflows, wraps to two lines if `allowWrap` is true; otherwise
// stays single-line at `minSize` so CSS ellipsis truncates cleanly.
export function solveTextFit(
  bounds: FitBounds,
  fitsSingleLine: (fontSize: number) => boolean,
): FitResult {
  const step = bounds.step && bounds.step > 0 ? bounds.step : FIT_STEP;
  const base = bounds.baseSize;
  const min = Math.min(base, bounds.minSize);

  if (fitsSingleLine(base)) {
    return { fontSize: base, wrapped: false };
  }

  if (base <= min || !fitsSingleLine(min)) {
    return { fontSize: min, wrapped: bounds.allowWrap };
  }

  const totalSteps = Math.max(1, Math.floor((base - min) / step));
  let lo = 0;
  let hi = totalSteps;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    const candidate = Math.min(base, Number((min + mid * step).toFixed(2)));
    if (fitsSingleLine(candidate)) {
      lo = mid;
    } else {
      hi = mid - 1;
    }
  }
  return {
    fontSize: Math.min(base, Number((min + lo * step).toFixed(2))),
    wrapped: false,
  };
}

// 1-2 non-auth hardware rows have enough vertical space inside a square tile to stack label over
// value when they still do not fit side by side at the minimum font size; 3-4 dense rows and auth
// rows stay single-line.
export function shouldStackStatRow(rowCount: number, fitsSideBySideAtMin: boolean, auth = false): boolean {
  return !auth && rowCount <= 2 && !fitsSideBySideAtMin;
}

// Inside a stacked hardware row, allow the label to wrap to 2 lines only when the tile box has
// enough vertical height for all rows without clipping.
export function canWrapStackedStatLabel(rowCount: number, boxHeight: number): boolean {
  return rowCount === 1 || boxHeight >= rowCount * 36;
}
