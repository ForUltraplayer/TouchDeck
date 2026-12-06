// @file stockSearchKey.ts
// @brief Enter key in the stock symbol search box: keeps it from submitting the button editor and
//        picks the first shown result. Plain TypeScript so `node --test` can run it.

import type { StockSearchHit } from "../types";

interface SearchKeyEvent {
  key: string;
  nativeEvent: { isComposing: boolean };
  preventDefault: () => void;
}

// `shown` is the result list on screen: null while a search is loading or before the first one.
export function onSearchKeyDown(
  e: SearchKeyEvent,
  shown: StockSearchHit[] | null,
  pick: (hit: StockSearchHit) => void,
) {
  if (e.key !== "Enter") return;
  // The box sits inside the editor <form>; Enter would save the tile with the old symbol and close.
  e.preventDefault();
  // Enter that ends a Korean IME composition only commits the syllable.
  if (!e.nativeEvent.isComposing && shown && shown.length > 0) pick(shown[0]);
}
