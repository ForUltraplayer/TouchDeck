/**
 * @file ColorPicker.tsx
 * @brief Color choice for a tile: preset swatches, an optional default swatch, and a custom color
 *        set with the system picker or typed as #RRGGBB. A custom color sits after the presets.
 */
import React, { useEffect, useState } from "react";
import { COLOR_PRESETS, parseHexColor } from "../color";
import { useI18n } from "../i18n";

type Props = {
  // Stored color; null, undefined or a value not in #RRGGBB form selects the default swatch
  value: string | null | undefined;
  // Called with upper-case #RRGGBB, or null for the default swatch
  onChange: (color: string | null) => void;
  // First swatch, meaning "no color of its own": a ring in `color`, or crossed out when null
  defaultSwatch?: { color: string | null; title: string };
  small?: boolean;
};

export const ColorPicker: React.FC<Props> = ({ value, onChange, defaultSwatch, small }) => {
  const { t } = useI18n();
  const current = value ? parseHexColor(value) : null;
  const [draft, setDraft] = useState(current ?? "");
  useEffect(() => setDraft(current ?? ""), [current]);
  const custom = current && !COLOR_PRESETS.includes(current) ? current : null;
  const draftValid = draft.trim() === "" || parseHexColor(draft) !== null;

  return (
    <div className={`color-picker ${small ? "color-picker-small" : ""}`}>
      {defaultSwatch && (
        <button
          type="button"
          className={`accent-dot color-swatch-default ${defaultSwatch.color ? "" : "color-swatch-none"} ${
            current === null ? "accent-dot-active" : ""
          }`}
          // A hollow ring, so a white default does not look like the white preset next to it
          style={
            defaultSwatch.color
              ? { boxShadow: `inset 0 0 0 4px ${defaultSwatch.color}, 0 0 0 1px rgba(148, 163, 184, 0.7)` }
              : undefined
          }
          title={defaultSwatch.title}
          aria-label={defaultSwatch.title}
          aria-pressed={current === null}
          onClick={() => onChange(null)}
        />
      )}
      {[...COLOR_PRESETS, ...(custom ? [custom] : [])].map((c) => (
        <button
          key={c}
          type="button"
          className={`accent-dot ${current === c ? "accent-dot-active" : ""}`}
          style={{ backgroundColor: c }}
          title={c}
          aria-label={c}
          aria-pressed={current === c}
          onClick={() => onChange(c)}
        />
      ))}
      <span className="color-custom">
        <input
          type="color"
          value={(current ?? defaultSwatch?.color ?? "#FFFFFF").toLowerCase()}
          title={t("color.pick")}
          aria-label={t("color.pick")}
          onChange={(e) => onChange(e.target.value.toUpperCase())}
        />
        <input
          type="text"
          className={`color-hex ${draftValid ? "" : "color-hex-invalid"}`}
          value={draft}
          maxLength={7}
          placeholder="#RRGGBB"
          spellCheck={false}
          title={draftValid ? t("color.custom") : t("color.invalid")}
          aria-label={t("color.custom")}
          aria-invalid={!draftValid}
          // Only a complete #RRGGBB is applied; anything else stays in the box until blur resets it
          onChange={(e) => {
            setDraft(e.target.value);
            const c = parseHexColor(e.target.value);
            if (c) onChange(c);
          }}
          onBlur={() => setDraft(current ?? "")}
          // The picker sits inside the editor <form>; Enter would save the tile and close it
          onKeyDown={(e) => {
            if (e.key === "Enter") e.preventDefault();
          }}
        />
      </span>
    </div>
  );
};
