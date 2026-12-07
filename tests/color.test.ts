// @file color.test.ts
// @brief Color presets stay readable and distinct on the default button color, and only a full
//        #RRGGBB is accepted (and stored upper-case) from typed or loaded colors.

import assert from "node:assert/strict";
import { test } from "node:test";
import { COLOR_PRESETS, parseHexColor } from "../src/color.ts";

const luminance = (hex: string) => {
  const [r, g, b] = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};

test("presets are 8 to 10 distinct #RRGGBB colors readable on the default button color", () => {
  assert.ok(COLOR_PRESETS.length >= 8 && COLOR_PRESETS.length <= 10);
  assert.equal(new Set(COLOR_PRESETS).size, COLOR_PRESETS.length);
  COLOR_PRESETS.forEach((c) => {
    assert.equal(parseHexColor(c), c);
    assert.ok(contrast(c, "#32353D") >= 4.4, `${c} on #32353D`);
  });
});

test("only a complete #RRGGBB is accepted, trimmed and upper-cased", () => {
  assert.equal(parseHexColor("#f472b6"), "#F472B6");
  assert.equal(parseHexColor(" #38BDF8 "), "#38BDF8");
  ["", "#", "#FFF", "F472B6", "#F472B", "#F472B6F", "#GGGGGG", "red", "rgb(1,2,3)"].forEach((v) =>
    assert.equal(parseHexColor(v), null, v),
  );
});
