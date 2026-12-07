/**
 * @file color.ts
 * @brief Color presets shared by the tile color pickers and the #RRGGBB check for typed colors.
 */

// Readable on the default button color (#32353D): every preset has a contrast ratio of at least
// 4.4 there. Hues are kept apart so neighbouring rows stay distinguishable.
export const COLOR_PRESETS = [
  "#FFFFFF", // white
  "#F87171", // red
  "#FB923C", // orange
  "#FBBF24", // amber
  "#A3E635", // lime
  "#34D399", // green
  "#38BDF8", // sky
  "#C4B5FD", // violet
  "#F9A8D4", // pink
];

// A typed or stored color as upper-case #RRGGBB, or null when it is not in that form.
export const parseHexColor = (text: string): string | null =>
  /^#[0-9a-f]{6}$/i.test(text.trim()) ? text.trim().toUpperCase() : null;
