/**
 * @file hotkey.ts
 * @brief Hotkey names shared by the recorder and the save check: turns a key press into the names
 *        the backend sends, reads typed hotkey text and finds names the backend does not know.
 *        No React, so the node test runner loads it directly.
 */
import type { ButtonAction } from "./types";

// Every name win_media.rs parse_vk accepts besides single letters and digits, upper case.
// tests/hotkey.test.ts compares the two.
export const SUPPORTED_KEYS = new Set([
  "CTRL", "CONTROL", "SHIFT", "ALT", "WIN", "META", "SUPER",
  "ENTER", "RETURN", "ESC", "ESCAPE", "SPACE", "TAB", "BACK", "BACKSPACE", "CAPS", "CAPSLOCK",
  "INS", "INSERT", "DEL", "DELETE", "HOME", "END", "PGUP", "PAGEUP", "PGDN", "PAGEDOWN",
  "UP", "DOWN", "LEFT", "RIGHT", "PRINTSCREEN", "PRTSC",
  "-", "MINUS", "=", "+", "EQUAL", "PLUS", "[", "]", "\\", ";", "'", ",", ".", "/", "`",
  ...Array.from({ length: 24 }, (_, i) => `F${i + 1}`),
  ...Array.from({ length: 10 }, (_, i) => [`NUM${i}`, `NUMPAD${i}`]).flat(),
  ...["ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "DECIMAL", "ENTER"].flatMap((k) => [`NUM${k}`, `NUMPAD${k}`]),
]);

// Physical key (KeyboardEvent.code) -> name. Codes not listed keep their own name (F13, Enter,
// PageUp, PrintScreen, ...).
const CODE_NAMES: Record<string, string> = {
  Minus: "-", Equal: "=", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Semicolon: ";",
  Quote: "'", Comma: ",", Period: ".", Slash: "/", Backquote: "`",
  Escape: "Esc", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
};

// The backend sends Windows key codes, and which physical key carries a letter or a punctuation
// code depends on the layout (AZERTY, Japanese). keyCode is that very code in WebView2, so it names
// those keys; it is 229 while an IME takes the press, and then the physical key decides.
const KEY_CODE_NAMES: Record<number, string> = {
  32: "Space", 186: ";", 187: "=", 188: ",", 189: "-", 190: ".", 191: "/", 192: "`",
  219: "[", 220: "\\", 221: "]", 222: "'",
};

type KeyPress = Pick<
  KeyboardEvent,
  "key" | "code" | "keyCode" | "ctrlKey" | "shiftKey" | "altKey" | "metaKey"
>;

// null while only modifiers are down
export function keyEventToTokens(e: KeyPress): string[] | null {
  if (/^(Control|Shift|Alt|Meta)(Left|Right)?$/.test(e.code || e.key)) return null;
  // Injected presses (an on-screen keyboard, say) can come without a code
  const physical = e.code || e.key;
  const main =
    (e.keyCode >= 48 && e.keyCode <= 57) || (e.keyCode >= 65 && e.keyCode <= 90)
      ? String.fromCharCode(e.keyCode)
      : KEY_CODE_NAMES[e.keyCode] ??
        CODE_NAMES[physical] ??
        physical.replace(/^(Key|Digit)(?=.$)/, "").replace(/^Numpad/, "Num");
  return [
    ...(e.ctrlKey ? ["Ctrl"] : []),
    ...(e.shiftKey ? ["Shift"] : []),
    ...(e.altKey ? ["Alt"] : []),
    ...(e.metaKey ? ["Win"] : []),
    main,
  ];
}

// "Ctrl + Shift + M" -> names. A "+" that ends the text after another "+" is the key itself.
export function parseHotkeyText(text: string): string[] {
  const keys = text
    .split("+")
    .map((s) => s.trim())
    .filter(Boolean);
  return /(^|\+)\s*\+\s*$/.test(text) ? [...keys, "+"] : keys;
}

// Names of a hotkey tile, or of the hotkey steps of a multi tile, that the backend cannot send
export function unsupportedKeys(action: ButtonAction): string[] {
  if (action.type === "multi") return action.steps.flatMap((st) => unsupportedKeys(st.action));
  if (action.type !== "hotkey") return [];
  return action.keys.filter((k) => !/^[A-Z0-9]$/i.test(k.trim()) && !SUPPORTED_KEYS.has(k.trim().toUpperCase()));
}
