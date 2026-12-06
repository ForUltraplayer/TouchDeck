// @file stockSearchKey.ts
// @brief Keys in the stock symbol search box: up/down move the highlighted result, Enter picks it
//        and never submits the button editor. Plain TypeScript so `node --test` can run it.

import type { StockSearchHit } from "../types";

interface SearchKeyEvent {
  key: string;
  nativeEvent: { isComposing: boolean };
  preventDefault: () => void;
}

// `shown` is the result list on screen: null while a search is loading or before the first one.
// `active` is the highlighted index, the one Enter picks.
export function onSearchKeyDown(
  e: SearchKeyEvent,
  shown: StockSearchHit[] | null,
  active: number,
  actions: { move: (index: number) => void; pick: (hit: StockSearchHit) => void },
) {
  const count = shown?.length ?? 0;
  if (e.key === "Enter") {
    // The box sits inside the editor <form>; Enter would save the tile with the old symbol and close.
    e.preventDefault();
    // Enter that ends a Korean IME composition only commits the syllable.
    if (!e.nativeEvent.isComposing && shown && count > 0) {
      actions.pick(shown[Math.min(Math.max(active, 0), count - 1)]);
    }
    return;
  }
  if ((e.key === "ArrowDown" || e.key === "ArrowUp") && count > 0 && !e.nativeEvent.isComposing) {
    // Without this the caret jumps to the start or end of the text.
    e.preventDefault();
    const step = e.key === "ArrowDown" ? 1 : -1;
    actions.move(Math.min(Math.max(active + step, 0), count - 1));
  }
}
