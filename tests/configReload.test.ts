// @file configReload.test.ts
// @brief Unit tests for initial page and live external config-reload page resolution.

import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveInitialPageIndex, resolveReloadPageIndex } from "../src/configReload.ts";

test("resolveInitialPageIndex handles absent, valid, out-of-range, and empty pages", () => {
  assert.equal(resolveInitialPageIndex(undefined, 3), 0);
  assert.equal(resolveInitialPageIndex(null, 3), 0);
  assert.equal(resolveInitialPageIndex(1, 3), 1);
  assert.equal(resolveInitialPageIndex(2, 3), 2);
  assert.equal(resolveInitialPageIndex(-1, 3), 0);
  assert.equal(resolveInitialPageIndex(3, 3), 0);
  assert.equal(resolveInitialPageIndex(1.5, 3), 0);
  assert.equal(resolveInitialPageIndex(0, 0), 0);
});

test("resolveReloadPageIndex switches only when external activePage changes", () => {
  assert.equal(resolveReloadPageIndex(0, null, 1, 3), 1);
  assert.equal(resolveReloadPageIndex(1, 1, 0, 3), 0);
  assert.equal(resolveReloadPageIndex(2, 1, 1, 3), null);
  assert.equal(resolveReloadPageIndex(2, null, null, 3), null);
});

test("resolveReloadPageIndex clamps current page and ignores invalid activePage", () => {
  assert.equal(resolveReloadPageIndex(3, null, null, 2), 1);
  assert.equal(resolveReloadPageIndex(1, 0, 99, 2), null);
  assert.equal(resolveReloadPageIndex(2, 0, -1, 2), 1);
  assert.equal(resolveReloadPageIndex(0, 0, 0, 0), 0);
});
