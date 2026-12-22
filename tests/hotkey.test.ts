// @file hotkey.test.ts
// @brief Hotkey recording by physical key (Shift + digit, "+", F13-F24, PrintScreen, numpad, IME,
//        other layouts), typed hotkey text, and the names refused on save. The supported names
//        match the backend's.

import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { keyEventToTokens, parseHotkeyText, SUPPORTED_KEYS, unsupportedKeys } from "../src/hotkey.ts";
import type { ButtonAction } from "../src/types.ts";

const press = (key: string, code: string, keyCode: number, mods = "") => ({
  key, code, keyCode,
  ctrlKey: mods.includes("c"), shiftKey: mods.includes("s"), altKey: mods.includes("a"), metaKey: mods.includes("w"),
});
const hotkey = (keys: string[]): ButtonAction => ({ type: "hotkey", keys });
// What a recording ends up as in the config: the field shows the names joined, saving splits them
const recorded = (...args: Parameters<typeof press>) => {
  const keys = parseHotkeyText(keyEventToTokens(press(...args))!.join(" + "));
  assert.deepEqual(unsupportedKeys(hotkey(keys)), [], keys.join(" + "));
  return keys;
};

test("Shift + a key records the key, not the character it types", () => {
  assert.deepEqual(recorded("!", "Digit1", 49, "cs"), ["Ctrl", "Shift", "1"]);
  assert.deepEqual(recorded(")", "Digit0", 48, "cs"), ["Ctrl", "Shift", "0"]);
  assert.deepEqual(recorded("+", "Equal", 187, "cs"), ["Ctrl", "Shift", "="]);
  assert.deepEqual(recorded("?", "Slash", 191, "cs"), ["Ctrl", "Shift", "/"]);
  assert.deepEqual(recorded("|", "Backslash", 220, "s"), ["Shift", "\\"]);
  assert.deepEqual(recorded("~", "Backquote", 192, "s"), ["Shift", "`"]);
});

test("F13-F24, PrintScreen and the numpad are recorded as keys of their own", () => {
  assert.deepEqual(recorded("F13", "F13", 124), ["F13"]);
  assert.deepEqual(recorded("F24", "F24", 135, "c"), ["Ctrl", "F24"]);
  assert.deepEqual(recorded("PrintScreen", "PrintScreen", 44, "a"), ["Alt", "PrintScreen"]);
  assert.deepEqual(recorded("1", "Numpad1", 97), ["Num1"]);
  assert.deepEqual(recorded("+", "NumpadAdd", 107, "c"), ["Ctrl", "NumAdd"]);
  assert.deepEqual(recorded("-", "NumpadSubtract", 109), ["NumSubtract"]);
  assert.deepEqual(recorded("*", "NumpadMultiply", 106), ["NumMultiply"]);
  assert.deepEqual(recorded("/", "NumpadDivide", 111), ["NumDivide"]);
  assert.deepEqual(recorded(".", "NumpadDecimal", 110), ["NumDecimal"]);
  assert.deepEqual(recorded("Enter", "NumpadEnter", 13), ["NumEnter"]);
});

test("an IME or another layout does not change which key is recorded", () => {
  assert.deepEqual(recorded("Process", "KeyA", 229, "c"), ["Ctrl", "A"]);
  assert.deepEqual(recorded("Process", "Digit1", 229, "cs"), ["Ctrl", "Shift", "1"]);
  assert.deepEqual(recorded("Process", "Slash", 229, "c"), ["Ctrl", "/"]);
  assert.deepEqual(recorded("\u3141", "KeyA", 65), ["A"]);
  // AZERTY: the key at the US Q sends the A code. Japanese: the key at the US ] sends the [ code.
  assert.deepEqual(recorded("a", "KeyQ", 65, "c"), ["Ctrl", "A"]);
  assert.deepEqual(recorded("[", "BracketRight", 219, "c"), ["Ctrl", "["]);
});

test("keys that recorded correctly before keep their names", () => {
  assert.deepEqual(recorded("M", "KeyM", 77, "cs"), ["Ctrl", "Shift", "M"]);
  assert.deepEqual(recorded("5", "Digit5", 53, "w"), ["Win", "5"]);
  assert.deepEqual(recorded(" ", "Space", 32, "c"), ["Ctrl", "Space"]);
  assert.deepEqual(recorded("Escape", "Escape", 27), ["Esc"]);
  assert.deepEqual(recorded("ArrowUp", "ArrowUp", 38, "a"), ["Alt", "Up"]);
  for (const [name, keyCode] of [["Enter", 13], ["Tab", 9], ["Backspace", 8], ["CapsLock", 20], ["Insert", 45],
    ["Delete", 46], ["Home", 36], ["End", 35], ["PageUp", 33], ["PageDown", 34], ["F5", 116], ["F12", 123]] as const) {
    assert.deepEqual(recorded(name, name, keyCode), [name]);
  }
});

test("a press without a physical code falls back to what it carries", () => {
  assert.deepEqual(recorded("a", "", 65, "c"), ["Ctrl", "A"]);
  assert.deepEqual(recorded("!", "", 49, "s"), ["Shift", "1"]);
  assert.deepEqual(recorded(" ", "", 32), ["Space"]);
  assert.deepEqual(recorded("ArrowLeft", "", 37), ["Left"]);
});

test("modifiers alone keep the recorder waiting", () => {
  for (const [key, code] of [["Control", "ControlLeft"], ["Shift", "ShiftRight"], ["Alt", "AltLeft"], ["Meta", "MetaLeft"],
    ["AltGraph", "AltRight"], ["HangulMode", "AltRight"], ["Shift", ""]]) {
    assert.equal(keyEventToTokens(press(key, code, 0)), null, `${key} ${code}`);
  }
});

test("typed text keeps a + key and still ignores a dangling separator", () => {
  assert.deepEqual(parseHotkeyText("Ctrl + Shift + M"), ["Ctrl", "Shift", "M"]);
  assert.deepEqual(parseHotkeyText("Ctrl++"), ["Ctrl", "+"]);
  assert.deepEqual(parseHotkeyText("Ctrl + Shift + +"), ["Ctrl", "Shift", "+"]);
  assert.deepEqual(parseHotkeyText("+"), ["+"]);
  assert.deepEqual(parseHotkeyText("Ctrl +"), ["Ctrl"]);
  assert.deepEqual(parseHotkeyText(""), []);
});

test("names the backend cannot send are found in hotkey tiles and multi steps only", () => {
  assert.deepEqual(unsupportedKeys(hotkey(["ctrl", " Shift ", "!", "Pause"])), ["!", "Pause"]);
  assert.deepEqual(keyEventToTokens(press("Pause", "Pause", 19, "c")), ["Ctrl", "Pause"]);
  assert.deepEqual(
    unsupportedKeys({
      type: "multi",
      steps: [
        { action: { type: "url", url: "!" }, delayMs: 0 },
        { action: hotkey(["Ctrl", "?"]), delayMs: 0 },
        { action: hotkey(["Ctrl", "C"]), delayMs: 0 },
      ],
    }),
    ["?"],
  );
  assert.deepEqual(unsupportedKeys({ type: "url", url: "!" }), []);
});

test("the supported names match win_media.rs parse_vk", () => {
  const source = readFileSync(new URL("../src-tauri/src/win_media.rs", import.meta.url), "utf8").replace(/\r/g, "");
  const body = source.match(/\nfn parse_vk[\s\S]*?\n}\n/)![0];
  const backend = [...body.matchAll(/^ +("[^=]*?|"=".*?) => Some/gm)].flatMap((arm) =>
    [...arm[1].matchAll(/"((?:\\.|[^"\\])+)"/g)].map((name) => name[1].replace("\\\\", "\\")),
  );
  assert.deepEqual([...SUPPORTED_KEYS].sort(), backend.sort());
});
