/**
 * @file ColorPicker.tsx
 * @brief Color choice for a tile: preset swatches, an optional default swatch, and a custom color
 *        set with the system picker or typed as #RRGGBB. A custom color sits after the presets.
 *        ColorPopover puts the same choice behind a swatch button.
 */
import React, { useEffect, useId, useRef, useState } from "react";
import { ChevronDown } from "lucide-react";
import { COLOR_PRESETS, parseHexColor } from "../color";
import { useI18n } from "../i18n";
import { keepEnter } from "../keepEnter";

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
          onKeyDown={keepEnter}
        />
      </span>
    </div>
  );
};

// The same choice in a popover under a button showing the current color. The popover sits in the
// top layer, so the scrolling editor body cannot clip it; a click outside or Esc closes it.
export const ColorPopover: React.FC<Props & { title: string; note?: string }> = ({ title, note, ...picker }) => {
  const id = useId();
  const pop = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const current = picker.value ? parseHexColor(picker.value) : null;
  const shown = current ?? picker.defaultSwatch?.color ?? null;

  // Under the button, right edges lined up, 8px inside the window on both sides; above the button
  // when the space below is too short. Measured once it shows, in the frame before it is first
  // drawn (it has no size yet while beforetoggle runs), so it never shows in the wrong place.
  const place = () => {
    const el = pop.current;
    const b = trigger.current?.getBoundingClientRect();
    if (!el || !b) return;
    const below = b.bottom + 6;
    el.style.left = `${Math.max(8, Math.min(b.right, window.innerWidth - 8) - el.offsetWidth)}px`;
    el.style.top = `${below + el.offsetHeight > window.innerHeight - 8 ? Math.max(8, b.top - 6 - el.offsetHeight) : below}px`;
  };

  // The popover stays where it opened: scrolling the body or resizing the window closes it
  useEffect(() => {
    if (!open) return;
    const close = () => pop.current?.hidePopover();
    const body = trigger.current?.closest(".modal-body");
    body?.addEventListener("scroll", close);
    window.addEventListener("resize", close);
    return () => {
      body?.removeEventListener("scroll", close);
      window.removeEventListener("resize", close);
    };
  }, [open]);

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="color-trigger"
        popoverTarget={id}
        aria-expanded={open}
        title={title}
        aria-label={title}
      >
        <span
          className={`color-trigger-dot ${shown ? "" : "color-swatch-none"}`}
          style={shown ? (current ? { backgroundColor: shown } : { boxShadow: `inset 0 0 0 3px ${shown}` }) : undefined}
        />
        <ChevronDown size={12} />
      </button>
      <div
        ref={pop}
        id={id}
        popover="auto"
        className="color-popover"
        onBeforeToggle={(e) => {
          if (e.newState === "open") requestAnimationFrame(place);
        }}
        onToggle={(e) => setOpen(e.newState === "open")}
      >
        <div className="color-popover-title">{title}</div>
        <ColorPicker {...picker} />
        {note && <div className="color-popover-note">{note}</div>}
      </div>
    </>
  );
};
