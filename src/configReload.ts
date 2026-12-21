/**
 * @file configReload.ts
 * @brief Pure page-selection helpers for initial config load and live external hot-reload.
 */

export const resolveInitialPageIndex = (
  activePage: number | null | undefined,
  pageCount: number,
): number => {
  if (pageCount <= 0) return 0;
  if (
    typeof activePage === "number" &&
    Number.isInteger(activePage) &&
    activePage >= 0 &&
    activePage < pageCount
  ) {
    return activePage;
  }
  return 0;
};

export const resolveReloadPageIndex = (
  currentPageIndex: number,
  prevActivePage: number | null,
  nextActivePage: number | null,
  nextPageCount: number,
): number | null => {
  if (nextPageCount <= 0) return 0;
  if (
    nextActivePage !== null &&
    Number.isInteger(nextActivePage) &&
    nextActivePage >= 0 &&
    nextActivePage < nextPageCount &&
    nextActivePage !== prevActivePage
  ) {
    return nextActivePage;
  }
  if (currentPageIndex >= nextPageCount) {
    return nextPageCount - 1;
  }
  return null;
};
