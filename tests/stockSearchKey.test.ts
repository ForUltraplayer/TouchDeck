// @file stockSearchKey.test.ts
// @brief Keys in the stock symbol search box: Enter must not submit the button editor (0.3.4
//        regression) and picks the highlighted result; up/down move the highlight.

import assert from "node:assert/strict";
import { test } from "node:test";
import { onSearchKeyDown } from "../src/components/stockSearchKey.ts";
import type { StockSearchHit } from "../src/types.ts";

const SAMSUNG: StockSearchHit = { market: "krx", symbol: "005930", name: "삼성전자" };
const SEMCO: StockSearchHit = { market: "krx", symbol: "009150", name: "삼성전기" };
const SDI: StockSearchHit = { market: "krx", symbol: "006400", name: "삼성SDI" };
const THREE = [SAMSUNG, SEMCO, SDI];

function press(key: string, shown: StockSearchHit[] | null, active = 0, isComposing = false) {
  let prevented = false;
  const picked: StockSearchHit[] = [];
  const moved: number[] = [];
  onSearchKeyDown({ key, nativeEvent: { isComposing }, preventDefault: () => (prevented = true) }, shown, active, {
    move: (i) => moved.push(i),
    pick: (h) => picked.push(h),
  });
  return { prevented, picked, moved };
}

test("Enter with results shown picks the first one instead of submitting the editor", () => {
  assert.deepEqual(press("Enter", [SAMSUNG, SEMCO]), { prevented: true, picked: [SAMSUNG], moved: [] });
});

test("Enter picks the highlighted result", () => {
  assert.deepEqual(press("Enter", THREE, 1).picked, [SEMCO]);
  assert.deepEqual(press("Enter", THREE, 2).picked, [SDI]);
  // A highlight left past a shorter list falls back to the last row.
  assert.deepEqual(press("Enter", [SAMSUNG], 2).picked, [SAMSUNG]);
});

test("Enter while loading, before a search or with no results still does not submit", () => {
  assert.deepEqual(press("Enter", null), { prevented: true, picked: [], moved: [] });
  assert.deepEqual(press("Enter", []), { prevented: true, picked: [], moved: [] });
});

test("Enter that ends an IME composition commits the syllable without picking", () => {
  assert.deepEqual(press("Enter", [SAMSUNG], 0, true), { prevented: true, picked: [], moved: [] });
});

test("up and down move the highlight within the list and keep the caret still", () => {
  assert.deepEqual(press("ArrowDown", THREE, 0), { prevented: true, picked: [], moved: [1] });
  assert.deepEqual(press("ArrowDown", THREE, 2).moved, [2]);
  assert.deepEqual(press("ArrowUp", THREE, 2).moved, [1]);
  assert.deepEqual(press("ArrowUp", THREE, 0).moved, [0]);
});

test("up and down do nothing without results or during an IME composition", () => {
  assert.deepEqual(press("ArrowDown", null), { prevented: false, picked: [], moved: [] });
  assert.deepEqual(press("ArrowDown", THREE, 0, true), { prevented: false, picked: [], moved: [] });
});

test("other keys pass through", () => {
  assert.deepEqual(press("a", [SAMSUNG]), { prevented: false, picked: [], moved: [] });
  assert.deepEqual(press("Tab", [SAMSUNG]), { prevented: false, picked: [], moved: [] });
});
