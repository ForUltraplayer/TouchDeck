/**
 * @file DataTileBody.tsx
 * @brief Inside of a data tile: up to four label / value rows read by the backend from local HTTP
 *        JSON, with a status icon per row (a key and a short word when the server wants a login; the
 *        word gives way to the key alone on a tile too narrow for it), or a lock while an imported
 *        tile waits for review.
 */
import React from "react";
import { KeyRound, Lock, TriangleAlert, Unplug } from "lucide-react";
import { dataKey, dataTileNotice, formatDataValue, MAX_DATA_ROWS, type DataStatus, type DataValueState, type DataWidget } from "../dataTile";
import { useI18n, type TKey } from "../i18n";
import { resolveRowValueColor, resolveTitleColor, STATE_COLORS } from "../metricColor";
import { FitStatRow } from "./FitText";

export const DATA_STATUS_KEYS: Record<DataStatus | "unconfirmed", TKey> = {
  ok: "data.status.ok",
  pending: "data.status.pending",
  unreachable: "data.status.unreachable",
  missing: "data.status.missing",
  format: "data.status.format",
  invalid: "data.status.invalid",
  auth: "data.status.auth",
  unconfirmed: "data.status.unconfirmed",
};

interface Props {
  action: DataWidget;
  values?: Record<string, DataValueState>;
  cellSize: number;
}

export const DataTileBody: React.FC<Props> = ({ action, values, cellSize }) => {
  const { t, language } = useI18n();
  const rows = (action.rows ?? []).slice(0, MAX_DATA_ROWS);

  const notice = dataTileNotice(action);
  if (notice === "noRows") {
    return <div className="widget-data-notice">{t("tile.dataNoRows")}</div>;
  }
  if (notice === "review") {
    return (
      <div className="widget-data-notice" title={t("data.confirmTitle")}>
        <Lock size={18} color="#FBBF24" />
        <span>{t("tile.dataConfirm")}</span>
      </div>
    );
  }

  return (
    <div className={`widget-stats-list ${rows.length >= 3 ? "widget-stats-dense" : ""}`}>
      {rows.map((row, i) => {
        const state = values?.[dataKey(row.url, row.pointer)];
        const status = state?.status ?? "pending";
        const ok = status === "ok";
        const tip = [row.label, t(DATA_STATUS_KEYS[status]), state?.message].filter(Boolean).join(" · ");
        const titleColor = resolveTitleColor(row.color);
        if (status === "auth") {
          const authText = t("tile.dataAuth");
          return (
            <FitStatRow
              key={i}
              label={row.label}
              value={
                <>
                  <KeyRound size={12} className="widget-data-icon" color="#FBBF24" />
                  <span>{authText}</span>
                </>
              }
              valueKey={`auth:${authText}`}
              titleColor={titleColor}
              valueColor={STATE_COLORS.unavailable}
              rowCount={rows.length}
              title={tip}
              auth
              fitKey={cellSize}
            />
          );
        }
        const formatted = formatDataValue(state, row, language);
        const valueColor = resolveRowValueColor(row, state);
        return (
          <FitStatRow
            key={i}
            label={row.label}
            value={
              <>
                {status === "unreachable" ? (
                  <Unplug size={12} className="widget-data-icon" />
                ) : !ok && status !== "pending" ? (
                  <TriangleAlert size={12} className="widget-data-icon" color="#FBBF24" />
                ) : null}
                {formatted}
              </>
            }
            valueKey={`${status}:${formatted}`}
            titleColor={titleColor}
            valueColor={valueColor}
            rowCount={rows.length}
            title={tip}
            fitKey={cellSize}
          />
        );
      })}
    </div>
  );
};
