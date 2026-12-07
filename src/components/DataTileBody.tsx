/**
 * @file DataTileBody.tsx
 * @brief Inside of a data tile: up to four label / value rows read by the backend from local HTTP
 *        JSON, with a status icon per row (a key and a short word when the server wants a login; the
 *        word gives way to the key alone on a tile too narrow for it), or a lock while an imported
 *        tile waits for review.
 */
import React from "react";
import { KeyRound, Lock, TriangleAlert, Unplug } from "lucide-react";
import { parseHexColor } from "../color";
import { dataKey, dataTileNotice, formatDataValue, MAX_DATA_ROWS, type DataStatus, type DataValueState } from "../dataTile";
import { useI18n, type TKey } from "../i18n";
import type { ButtonAction } from "../types";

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
  action: Extract<ButtonAction, { type: "widget" }>;
  values?: Record<string, DataValueState>;
  // Value color of a row without its own color
  textColor: string;
}

export const DataTileBody: React.FC<Props> = ({ action, values, textColor }) => {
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
        if (status === "auth") {
          return (
            <div key={i} className="widget-stat-row widget-stat-auth" title={tip}>
              <span className="widget-k">{row.label}</span>
              <span className="widget-v widget-v-auth">
                <KeyRound size={12} className="widget-data-icon" color="#FBBF24" />
                <span>{t("tile.dataAuth")}</span>
              </span>
            </div>
          );
        }
        return (
          <div key={i} className="widget-stat-row" title={tip}>
            <span className="widget-k">{row.label}</span>
            <span className="widget-v" style={{ color: ok ? (parseHexColor(row.color ?? "") ?? textColor) : "#94A3B8" }}>
              {status === "unreachable" ? (
                <Unplug size={12} className="widget-data-icon" />
              ) : !ok && status !== "pending" ? (
                <TriangleAlert size={12} className="widget-data-icon" color="#FBBF24" />
              ) : null}
              {formatDataValue(state, row, language)}
            </span>
          </div>
        );
      })}
    </div>
  );
};
