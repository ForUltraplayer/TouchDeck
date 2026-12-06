// @file stockSearchKey.test.ts
// @brief Enter in the stock symbol search box must not submit the button editor (0.3.4 regression).

import assert from "node:assert/strict";
import { test } from "node:test";
import { onSearchKeyDown } from "../src/components/stockSearchKey.ts";
import type { StockSearchHit } from "../src/types.ts";

const SAMSUNG: StockSearchHit = { market: "krx", symbol: "005930", name: "삼성전자" };
const SEMCO: StockSearchHit = { market: "krx", symbol: "009150", name: "삼성전기" };

function press(key: string, shown: StockSearchHit[] | null, isComposing = false) {
  let prevented = false;
  const picked: StockSearchHit[] = [];
  onSearchKeyDown(
    { key, nativeEvent: { isComposing }, preventDefault: () => (prevented = true) },
    shown,
    (h) => picked.push(h),
  );
  return { prevented, picked };
}

test("Enter with results shown picks the first one instead of submitting the editor", () => {
  assert.deepEqual(press("Enter", [SAMSUNG, SEMCO]), { prevented: true, picked: [SAMSUNG] });
});

test("Enter while loading, before a search or with no results still does not submit", () => {
  assert.deepEqual(press("Enter", null), { prevented: true, picked: [] });
  assert.deepEqual(press("Enter", []), { prevented: true, picked: [] });
});

test("Enter that ends an IME composition commits the syllable without picking", () => {
  assert.deepEqual(press("Enter", [SAMSUNG], true), { prevented: true, picked: [] });
});

test("other keys pass through", () => {
  assert.deepEqual(press("a", [SAMSUNG]), { prevented: false, picked: [] });
  assert.deepEqual(press("ArrowDown", [SAMSUNG]), { prevented: false, picked: [] });
});
