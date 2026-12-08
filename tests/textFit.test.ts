// @file textFit.test.ts
// @brief Pure text-fitting solver tests: keeps base size when text fits, shrinks to the largest
//        fitting step down to the readable floor, wraps to two lines only when allowed and still
//        overflowing at the minimum size, and decides hardware stat-row stacking by row count.

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  canWrapStackedStatLabel,
  LABEL_MIN_FONT,
  labelFitBounds,
  minFontForBase,
  shouldStackStatRow,
  solveTextFit,
  STAT_MIN_FONT,
} from "../src/textFit.ts";

// Simulates a string whose rendered width scales linearly with font size (width = units * fontSize)
const linearWidth = (units: number, maxWidth: number) => (fontSize: number) => units * fontSize <= maxWidth;

test("keeps the base font size and single line when text already fits", () => {
  const res = solveTextFit({ baseSize: 13, minSize: 9, allowWrap: true }, linearWidth(5, 100));
  assert.deepEqual(res, { fontSize: 13, wrapped: false });
});

test("shrinks down to the largest 0.5px step that fits on a single line", () => {
  // Needs fontSize <= 100 / 9.2 = 10.869 -> largest 0.5px step is 10.5
  const res = solveTextFit({ baseSize: 13, minSize: 9, step: 0.5, allowWrap: true }, linearWidth(9.2, 100));
  assert.deepEqual(res, { fontSize: 10.5, wrapped: false });

  // Exactly fits at minSize (9.0) -> stays single-line, does not wrap
  const exactMin = solveTextFit({ baseSize: 13, minSize: 9, step: 0.5, allowWrap: true }, linearWidth(100 / 9, 100));
  assert.deepEqual(exactMin, { fontSize: 9, wrapped: false });
});

test("wraps to two lines when still overflowing at the minimum font size and layout allows", () => {
  // Even at 9px, 15 * 9 = 135 > 100
  const wrapped = solveTextFit({ baseSize: 13, minSize: 9, allowWrap: true }, linearWidth(15, 100));
  assert.deepEqual(wrapped, { fontSize: 9, wrapped: true });

  // When wrapping is disallowed (dense row / single-line subtext), stays single-line at minSize for ellipsis
  const truncated = solveTextFit({ baseSize: 10.5, minSize: STAT_MIN_FONT, allowWrap: false }, linearWidth(15, 100));
  assert.deepEqual(truncated, { fontSize: STAT_MIN_FONT, wrapped: false });
});

test("handles baseSize <= minSize gracefully without inflating font size", () => {
  const fits = solveTextFit({ baseSize: 9, minSize: 10, allowWrap: true }, linearWidth(5, 100));
  assert.deepEqual(fits, { fontSize: 9, wrapped: false });

  const overflows = solveTextFit({ baseSize: 9, minSize: 10, allowWrap: true }, linearWidth(20, 100));
  assert.deepEqual(overflows, { fontSize: 9, wrapped: true });
});

test("minFontForBase respects the readable floor and never exceeds baseSize", () => {
  assert.equal(minFontForBase(13, LABEL_MIN_FONT), 9.5);
  assert.equal(minFontForBase(10, LABEL_MIN_FONT), 9);
  assert.equal(minFontForBase(8, LABEL_MIN_FONT), 8);
  assert.equal(minFontForBase(20, LABEL_MIN_FONT), 14.5);
});

test("hardware stat rows stack only for 1-2 non-auth rows when side-by-side overflows at minimum font", () => {
  assert.equal(shouldStackStatRow(1, true), false);
  assert.equal(shouldStackStatRow(1, false), true);
  assert.equal(shouldStackStatRow(2, true), false);
  assert.equal(shouldStackStatRow(2, false), true);
  assert.equal(shouldStackStatRow(3, false), false);
  assert.equal(shouldStackStatRow(4, false), false);
  // C-02 / C-11: auth rows never stack so the key icon stays on the right
  assert.equal(shouldStackStatRow(1, false, true), false);
  assert.equal(shouldStackStatRow(2, false, true), false);

  // Stacked label 2-line wrap requires enough vertical box height for multi-row tiles
  assert.equal(canWrapStackedStatLabel(1, 50), true);
  assert.equal(canWrapStackedStatLabel(2, 60), false);
  assert.equal(canWrapStackedStatLabel(2, 72), true);
});

// C-06: large manual fontSize on small tiles (76px) caps base/min sizes to available height,
// and bottom overlays (media mini title, folder count) reserve space or stay single-line.
test("labelFitBounds caps large manual font sizes to fit inside small tiles and around overlays", () => {
  const smallLargeFont = labelFitBounds(24, 76);
  // 76 - 36 (icon) - 16 (pad+gap) = 24px -> 1 line <= 20.5px, 2 lines <= 10px
  assert.ok(smallLargeFont.baseSize <= 20.5, `baseSize=${smallLargeFont.baseSize}`);
  assert.ok(smallLargeFont.minSize * 2 * 1.15 <= 24, `2-line height=${smallLargeFont.minSize * 2 * 1.15}`);
  assert.equal(smallLargeFont.allowWrap, true);

  // Media play/pause with mini title disables 2-line wrap to avoid overlapping bottom text
  const withMini = labelFitBounds(13, 128, { hasMiniTitle: true });
  assert.equal(withMini.allowWrap, false);

  // Folder tile reserves bottom space for the folder count badge
  const folderSmall = labelFitBounds(18, 76, { hasFolderCount: true });
  assert.ok(folderSmall.baseSize < smallLargeFont.baseSize);
});

// Section 5: non-multiple (base - min) / step never exceeds base and picks largest valid step
test("solveTextFit handles non-multiple (base - min) / step accurately", () => {
  // base=13.3, min=9, step=0.5 -> candidates: 9, 9.5, 10, 10.5, 11, 11.5, 12, 12.5, 13
  const res = solveTextFit({ baseSize: 13.3, minSize: 9, step: 0.5, allowWrap: false }, linearWidth(8, 100));
  // 100 / 8 = 12.5 -> exact largest step is 12.5
  assert.deepEqual(res, { fontSize: 12.5, wrapped: false });
  // Fits at 13.0 but not 13.3 (13.3 * 7.6 = 101.08 > 100, 13.0 * 7.6 = 98.8 <= 100)
  const nearBase = solveTextFit({ baseSize: 13.3, minSize: 9, step: 0.5, allowWrap: false }, linearWidth(7.6, 100));
  assert.deepEqual(nearBase, { fontSize: 13, wrapped: false });
});
