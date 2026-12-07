/**
 * @file DataTileEditor.tsx
 * @brief Editor section of a hardware tile on a data source (the source card is picked by the
 *        button editor): what to install, where to get it and how to set it up, the connection
 *        check, the sensor picker (a step over the whole editor card), manual URL entry, the shown
 *        rows with their digits and colors, the refresh interval and the review of an imported
 *        tile's URLs.
 */
import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ChevronDown,
  ChevronRight,
  ExternalLink,
  ListChecks,
  Plus,
  RefreshCw,
  ShieldBan,
  ShieldOff,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import { api } from "../api";
import { ColorPicker } from "./ColorPicker";
import {
  DATA_INTERVALS,
  dataKey,
  DEFAULT_DATA_INTERVAL,
  filterGroups,
  formatDataValue,
  groupItems,
  isLoopbackUrl,
  isPointer,
  MANUAL_SOURCE,
  MAX_DATA_ROWS,
  OTHER_DEVICE,
  portOf,
  rowFromItem,
  type DataCredentialInfo,
  type DataRow,
  type DataSourceDef,
  type DataStatus,
  type DataValueState,
  type FirewallStatus,
  type SourceItem,
  type SourceProbe,
} from "../dataTile";
import { isTKey, useI18n, type TKey } from "../i18n";
import { DATA_STATUS_KEYS } from "./DataTileBody";
import type { ButtonAction } from "../types";

type DataWidget = Extract<ButtonAction, { type: "widget" }>;

interface Props {
  action: DataWidget;
  onChange: (next: DataWidget) => void;
  // Built-in data sources, and the one picked (MANUAL_SOURCE for typed URLs)
  sources: DataSourceDef[];
  mode: string;
  // The tile's text color, used by a row without its own color
  textColor: string;
}

const DIGITS = [0, 1, 2, 3];
// Shown in the digits choice when the row has no number to show yet
const SAMPLE_VALUE = 12.345;

const HINT_KEYS: Partial<Record<DataStatus, TKey>> = {
  unreachable: "data.hint.unreachable",
  auth: "data.hint.auth",
  format: "data.hint.format",
  invalid: "data.urlInvalid",
};

const originOf = (url: string) => /^http:\/\/[^/?]*/i.exec(url)?.[0] ?? "";

// These boxes sit inside the editor <form>; Enter would save the tile and close it.
const keepEnter = (e: React.KeyboardEvent) => {
  if (e.key === "Enter") e.preventDefault();
};

const StatusBadge: React.FC<{ status: DataStatus }> = ({ status }) => {
  const { t } = useI18n();
  return <span className={`data-status data-status-${status}`}>{t(DATA_STATUS_KEYS[status])}</span>;
};

export const DataTileEditor: React.FC<Props> = ({ action, onChange, sources, mode, textColor }) => {
  const { t, language } = useI18n();
  const rows = action.rows ?? [];
  const confirmed = action.confirmed === true;
  // An imported tile allowed in this editor sends nothing on its own until it is saved, and its
  // review box stays so the allow can be taken back. A tile without rows (an older version saved
  // it without them) has no address to review: it is set up like a new tile.
  const [allowedAtOpen] = useState(confirmed || rows.length === 0);
  const allowed = confirmed || allowedAtOpen;
  const [creds, setCreds] = useState<DataCredentialInfo[]>([]);
  // null: the source's default address; "" is a cleared field, not the default
  const [baseUrl, setBaseUrl] = useState<string | null>(() => originOf(rows.find((r) => r.preset)?.url ?? "") || null);
  const [probe, setProbe] = useState<SourceProbe | null>(null);
  const [probing, setProbing] = useState(false);
  const [query, setQuery] = useState("");
  const [user, setUser] = useState("");
  const [pass, setPass] = useState("");
  const [authError, setAuthError] = useState("");
  // The login form is folded away: LHM 0.9.6 breaks a saved login on restart (LHM issue #1552)
  const [authOpen, setAuthOpen] = useState(false);
  const [firewall, setFirewall] = useState<FirewallStatus | null>(null);
  const [firewallBusy, setFirewallBusy] = useState(false);
  const [firewallError, setFirewallError] = useState("");
  const [manualUrl, setManualUrl] = useState("http://127.0.0.1:");
  const [manualPointer, setManualPointer] = useState("/");
  const [preview, setPreview] = useState<DataValueState | null>(null);
  // The editor card the picker covers while open; the rows as they were when it opened
  const [pickerHost, setPickerHost] = useState<HTMLElement | null>(null);
  const [rowsBeforePicker, setRowsBeforePicker] = useState<DataRow[]>([]);
  const [device, setDevice] = useState<string | null>(null);
  const [kind, setKind] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const [advanced, setAdvanced] = useState(false);
  // Current number of each row, for the digits choice
  const [rowValues, setRowValues] = useState<Record<string, number>>({});
  const anchor = useRef<HTMLSpanElement>(null);
  // Only the latest connection check and preview may land
  const probeSeq = useRef(0);
  const previewSeq = useRef(0);
  const firewallSeq = useRef(0);

  const source = sources.find((s) => s.id === mode) ?? null;
  const base = baseUrl ?? source?.baseUrl ?? "";
  const port = portOf(base);
  const savedLogin = creds.find((c) => c.port === port) ?? null;
  // The block rule is named for LHM's web server, so only its card offers it
  const firewallPort = source?.id === "lhm" ? port : null;

  const update = (patch: Partial<DataWidget>) => onChange({ ...action, ...patch });
  // Rows added to a tile allowed at open are the user's own: the tile is confirmed with them.
  const setRows = (next: DataRow[]) =>
    update({ rows: next.slice(0, MAX_DATA_ROWS), ...(allowed && !confirmed ? { confirmed: true } : {}) });

  const runProbe = (src: DataSourceDef, url: string) => {
    const seq = ++probeSeq.current;
    const land = (next: SourceProbe) => {
      if (seq !== probeSeq.current) return;
      setProbe(next);
      setProbing(false);
      // Device and type picked for another list could hide everything in this one
      setDevice(null);
      setKind(null);
    };
    setProbing(true);
    api
      .probeDataSource(src.id, url)
      .then(land)
      .catch(() => land({ status: "unreachable", message: null, items: [] }));
  };

  useEffect(() => {
    api.getDataCredentials().then(setCreds).catch(() => {});
  }, []);

  // Reading the rule needs no admin and sends nothing over the network. Only the latest port lands.
  const readFirewall = (target: number) => {
    const seq = ++firewallSeq.current;
    api
      .getFirewallStatus(target)
      .then((next) => {
        if (seq === firewallSeq.current) setFirewall(next);
      })
      .catch((e) => {
        if (seq !== firewallSeq.current) return;
        setFirewall(null);
        setFirewallError(t("data.fw.readFailed", { error: String(e) }));
      });
  };

  useEffect(() => {
    firewallSeq.current += 1;
    setFirewall(null);
    setFirewallError("");
    if (firewallPort !== null) readFirewall(firewallPort);
  }, [firewallPort]);

  // Refusing the UAC prompt or a failed netsh shows its message; the rule is read again either way.
  const setBlocked = (target: number, blocked: boolean) => {
    setFirewallBusy(true);
    setFirewallError("");
    api
      .setFirewallBlock(target, blocked)
      .catch((e) => setFirewallError(t("data.fw.failed", { error: String(e) })))
      .finally(() => {
        setFirewallBusy(false);
        readFirewall(target);
      });
  };

  // The source checks its connection as soon as it shows, except on an imported tile still under
  // review: nothing is requested for it until the user asks. Another source drops the old result.
  useEffect(() => {
    probeSeq.current += 1;
    setProbe(null);
    setProbing(false);
    if (source && allowedAtOpen) runProbe(source, base);
    // Not on every keystroke of the address: the check button does that.
  }, [source?.id]);

  // Same rule as the tile: an imported tile under review sends nothing.
  const rowKeys = rows.map((r) => dataKey(r.url, r.pointer)).join("\n");
  useEffect(() => {
    if (!allowedAtOpen) return;
    rows
      .slice(0, MAX_DATA_ROWS)
      .filter((r) => isLoopbackUrl(r.url) && isPointer(r.pointer) && !(dataKey(r.url, r.pointer) in rowValues))
      .forEach((r) =>
        api
          .testDataUrl(r.url, r.pointer)
          .then(({ status, value }) => {
            if (status === "ok" && typeof value === "number") {
              setRowValues((prev) => ({ ...prev, [dataKey(r.url, r.pointer)]: value }));
            }
          })
          .catch(() => {})
      );
  }, [rowKeys]);

  const items = probe?.items ?? [];
  const allGroups = useMemo(() => groupItems(probe?.items ?? [], source?.devices ?? []), [probe, source]);
  // Device tabs and types only for what the list has, and only when there is a choice
  const deviceKeys = [...(source?.devices ?? []).map((d) => d.key), OTHER_DEVICE].filter((key) =>
    allGroups.some((g) => g.device === key)
  );
  const kinds = Array.from(new Set(items.flatMap((i) => (i.kind ? [i.kind] : []))));

  const textOr = (key: string, fallback: string) => (isTKey(key) ? t(key) : fallback);

  const pickedIndex = (item: SourceItem) =>
    rows.findIndex((r) => r.preset?.source === mode && r.preset.sensorId === item.id && r.url === item.url);

  const toggleItem = (item: SourceItem) => {
    const idx = pickedIndex(item);
    if (idx >= 0) setRows(rows.filter((_, i) => i !== idx));
    else if (rows.length < MAX_DATA_ROWS) setRows([...rows, rowFromItem(item, mode)]);
  };

  const openPicker = () => {
    setRowsBeforePicker(rows);
    setPickerHost(anchor.current?.closest<HTMLElement>(".modal-card") ?? null);
  };

  const saveLogin = (username: string, password: string) => {
    if (port === null) return;
    // Basic auth cannot carry a colon in the user name
    if (username.includes(":")) {
      setAuthError(t("data.authColon"));
      return;
    }
    setAuthError("");
    api
      .setDataCredentials(port, username, password)
      .then(() => {
        setPass("");
        api.getDataCredentials().then(setCreds).catch(() => {});
        if (source && allowed) runProbe(source, base);
      })
      .catch((e) => setAuthError(t("data.authFailed", { error: String(e) })));
  };

  const manualValid = isLoopbackUrl(manualUrl) && isPointer(manualPointer);

  const { shown, idle } = filterGroups(
    allGroups,
    { query, device, type: kind, showAll },
    (item) => pickedIndex(item) >= 0
  );

  const picker = (
    <div className="data-picker" role="dialog" aria-label={t("data.sensors")}>
      <div className="modal-header">
        <span>{t("data.pickerTitle", { n: rows.length, max: MAX_DATA_ROWS })}</span>
      </div>
      {deviceKeys.length > 1 && (
        <div className="data-device-tabs" role="tablist">
          {[null, ...deviceKeys].map((key) => (
            <button
              key={key ?? ""}
              type="button"
              role="tab"
              aria-selected={device === key}
              className={`data-device-tab ${device === key ? "data-device-tab-on" : ""}`}
              onClick={() => setDevice(key)}
            >
              {textOr(`data.device.${key ?? "all"}`, key ?? "")}
            </button>
          ))}
        </div>
      )}
      <div className="data-picker-filters">
        <div className="data-picker-search">
          <input
            type="text"
            placeholder={t("data.search")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={keepEnter}
          />
          {kinds.length > 1 && (
            <select value={kind ?? ""} onChange={(e) => setKind(e.target.value || null)}>
              {[null, ...kinds].map((k) => (
                <option key={k ?? ""} value={k ?? ""}>
                  {t("data.typeFilter", { type: k ? textOr(`data.type.${k}`, k) : t("data.type.all") })}
                </option>
              ))}
            </select>
          )}
        </div>
        <label className="check-pill">
          <input type="checkbox" checked={showAll} onChange={(e) => setShowAll(e.target.checked)} />
          {idle > 0 ? t("data.showAll", { n: idle }) : t("data.showAllNone")}
        </label>
      </div>
      <div className="data-picker-list">
        {shown.length === 0 && <div className="hint-text">{t("data.noSensors")}</div>}
        {shown.map((g) => (
          <div key={g.id} className="data-sensor-group">
            <div className="data-sensor-group-name">{g.name}</div>
            {g.items.map((item) => {
              const checked = pickedIndex(item) >= 0;
              return (
                <label key={item.id} className="data-sensor">
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={!checked && rows.length >= MAX_DATA_ROWS}
                    onChange={() => toggleItem(item)}
                  />
                  <span className="data-sensor-label">{item.label}</span>
                  <span className="data-sensor-meta">
                    {[item.kind && textOr(`data.type.${item.kind}`, item.kind), item.display].filter(Boolean).join(" · ")}
                  </span>
                </label>
              );
            })}
          </div>
        ))}
      </div>
      <div className="modal-footer">
        <button
          type="button"
          className="btn-secondary"
          onClick={() => {
            setRows(rowsBeforePicker);
            setPickerHost(null);
          }}
        >
          {t("data.pickerBack")}
        </button>
        <button type="button" className="btn-primary" onClick={() => setPickerHost(null)}>
          {t("data.pickerDone")}
        </button>
      </div>
    </div>
  );
  const probeHint = probe ? HINT_KEYS[probe.status] : undefined;

  return (
    <>
      <span ref={anchor} hidden />
      {pickerHost && createPortal(picker, pickerHost)}
      {!allowedAtOpen && (
        <div className="data-confirm">
          <div className="data-confirm-title">
            <TriangleAlert size={14} color="#FBBF24" /> {t("data.confirmTitle")}
          </div>
          {rows.map((r, i) => (
            <code key={i} className="data-url">
              {r.url} {r.pointer}
            </code>
          ))}
          <label className="check-pill">
            <input type="checkbox" checked={confirmed} onChange={(e) => update({ confirmed: e.target.checked })} />
            {t("data.confirmAllow")}
          </label>
        </div>
      )}

      {source && (
        <div className="data-source-box">
          <div className="data-source-line">
            <span className="data-source-key">{t("data.requires")}</span>
            <span>{source.requires}</span>
          </div>
          <div className="data-source-line">
            <span className="data-source-key">{t("data.download")}</span>
            <button
              type="button"
              className="btn-secondary"
              onClick={() => api.executeAction({ type: "url", url: source.download }).catch(() => {})}
            >
              <ExternalLink size={13} /> {t("data.openDownload")}
            </button>
          </div>
          <div className="data-source-key">{t("data.setup")}</div>
          <ol className="data-steps">
            {source.setup.map((key) => (
              <li key={key}>{textOr(key, key)}</li>
            ))}
          </ol>
          {source.warnings.length > 0 && (
            <div className="data-warning">
              <div className="data-source-key">
                <TriangleAlert size={13} color="#FBBF24" /> {t("data.caution")}
              </div>
              {source.warnings.map((key) => (
                <p key={key}>{textOr(key, key)}</p>
              ))}
            </div>
          )}

          <div className="field-row">
            <label>{t("data.baseUrl")}</label>
            <div className="inline-group">
              <input
                type="text"
                value={base}
                onChange={(e) => setBaseUrl(e.target.value.trim())}
                onKeyDown={keepEnter}
                spellCheck={false}
              />
              <button
                type="button"
                className="btn-secondary"
                disabled={probing || !allowed || !isLoopbackUrl(base)}
                onClick={() => runProbe(source, base)}
              >
                <RefreshCw size={13} /> {t(probing ? "data.checking" : "data.check")}
              </button>
            </div>
            {probe && (
              <div className="data-probe">
                <StatusBadge status={probe.status} />
                {probeHint && <span className="hint-text">{t(probeHint)}</span>}
                {probe.status === "auth" && source.auth === "basic" && !authOpen && (
                  <button type="button" className="btn-secondary" onClick={() => setAuthOpen(true)}>
                    {t("data.authOpen")}
                  </button>
                )}
                {probe.message && probe.status !== "ok" && <span className="hint-text">({probe.message})</span>}
              </div>
            )}
          </div>

          {firewallPort !== null && (
            <div className="field-row">
              <label>{t("data.firewall")}</label>
              {firewall && (
                <div className="data-probe">
                  <span className={`hint-text ${firewall.ruleExists && !firewall.blocked ? "data-fw-off" : ""}`}>
                    {t(
                      firewall.blocked ? "data.fw.blocked" : firewall.ruleExists ? "data.fw.ruleOff" : "data.fw.none",
                      { port: firewall.port }
                    )}
                  </span>
                  {!firewall.firewallOn && <span className="hint-text data-fw-off">{t("data.fw.off")}</span>}
                </div>
              )}
              {firewall && (
                <div className="inline-group">
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={firewallBusy}
                    onClick={() => setBlocked(firewall.port, !firewall.ruleExists)}
                  >
                    {firewall.ruleExists ? <ShieldOff size={13} /> : <ShieldBan size={13} />}{" "}
                    {t(firewallBusy ? "data.fw.waiting" : firewall.ruleExists ? "data.fw.unblock" : "data.fw.block")}
                  </button>
                  <span className="hint-text">{t("data.fw.uac")}</span>
                </div>
              )}
              {firewallError && <div className="hint-text data-error">{firewallError}</div>}
            </div>
          )}

          {source.auth === "basic" && (
            <button
              type="button"
              className="data-fold"
              aria-expanded={authOpen}
              onClick={() => setAuthOpen(!authOpen)}
            >
              {authOpen ? <ChevronDown size={13} /> : <ChevronRight size={13} />} {t("data.authFold")}
              {savedLogin && <span className="hint-text">({t("data.authFoldSaved")})</span>}
            </button>
          )}
          {source.auth === "basic" && authOpen && (
            <div className="field-row">
              <label>{t("data.auth")}</label>
              {source.id === "lhm" && <div className="hint-text">{t("source.lhm.authNote")}</div>}
              <div className="data-auth">
                <input
                  type="text"
                  placeholder={t("data.username")}
                  value={user}
                  autoComplete="off"
                  onChange={(e) => setUser(e.target.value)}
                  onKeyDown={keepEnter}
                />
                <input
                  type="password"
                  placeholder={t("data.password")}
                  value={pass}
                  autoComplete="new-password"
                  onChange={(e) => setPass(e.target.value)}
                  onKeyDown={keepEnter}
                />
                <button
                  type="button"
                  className="btn-secondary"
                  disabled={port === null || (!user && !pass)}
                  onClick={() => saveLogin(user, pass)}
                >
                  {t("data.authSave")}
                </button>
              </div>
              <div className="inline-group">
                <span className="hint-text">
                  {savedLogin ? t("data.authSaved", { user: savedLogin.username }) : t("data.authNone")}
                </span>
                {savedLogin && (
                  <button type="button" className="btn-secondary" onClick={() => saveLogin("", "")}>
                    {t("data.authClear")}
                  </button>
                )}
              </div>
              {authError && <div className="hint-text data-error">{authError}</div>}
            </div>
          )}

          {probe?.status === "ok" && (
            <div className="field-row">
              <label>{t("data.sensors")}</label>
              <button type="button" className="btn-secondary data-open-picker" onClick={openPicker}>
                <ListChecks size={14} /> {t("data.openPicker")}
              </button>
            </div>
          )}
        </div>
      )}

      {mode === MANUAL_SOURCE && (
        <div className="data-source-box">
          <div className="two-col">
            <div>
              <label>{t("data.url")}</label>
              <input
                type="text"
                value={manualUrl}
                spellCheck={false}
                onChange={(e) => setManualUrl(e.target.value.trim())}
                onKeyDown={keepEnter}
              />
            </div>
            <div>
              <label>{t("data.pointer")}</label>
              <input
                type="text"
                value={manualPointer}
                spellCheck={false}
                onChange={(e) => setManualPointer(e.target.value)}
                onKeyDown={keepEnter}
              />
            </div>
          </div>
          <div className="inline-group">
            <button
              type="button"
              className="btn-secondary"
              disabled={!manualValid}
              onClick={() => {
                const seq = ++previewSeq.current;
                setPreview(null);
                api
                  .testDataUrl(manualUrl, manualPointer)
                  .then((v) => seq === previewSeq.current && setPreview(v))
                  .catch(() => {});
              }}
            >
              <RefreshCw size={13} /> {t("data.preview")}
            </button>
            <button
              type="button"
              className="btn-secondary"
              disabled={!manualValid || rows.length >= MAX_DATA_ROWS}
              onClick={() => setRows([...rows, { label: "VAL", url: manualUrl, pointer: manualPointer }])}
            >
              <Plus size={13} /> {t("data.addRow")}
            </button>
            {preview && (
              <span className="data-probe">
                <StatusBadge status={preview.status} />
                <span className="hint-text">
                  {formatDataValue(preview, { label: "", url: manualUrl, pointer: manualPointer }, language)}
                  {preview.message ? ` (${preview.message})` : ""}
                </span>
              </span>
            )}
          </div>
          {!manualValid && manualUrl.length > "http://127.0.0.1:".length && (
            <div className="hint-text data-error">{t("data.urlInvalid")}</div>
          )}
          <div className="hint-text">{t("data.manualHint")}</div>
        </div>
      )}

      <div className="field-row">
        <div className="data-rows-head">
          <label>{t("data.rows", { n: rows.length, max: MAX_DATA_ROWS })}</label>
          {rows.length > 0 && (
            <label className="check-pill data-advanced">
              <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} />
              {t("data.advanced")}
            </label>
          )}
        </div>
        {rows.length === 0 && <div className="hint-text">{t("data.noRows")}</div>}
        {rows.length > 0 && (
          <div className="data-row-fields data-row-head">
            <span>{t("data.rowLabel")}</span>
            <span>{t("data.unit")}</span>
            <span>{t("data.decimals")}</span>
            {/* Under the delete button */}
            <span className="data-row-head-spacer" />
          </div>
        )}
        {rows.map((row, i) => {
          const patch = (p: Partial<DataRow>) => setRows(rows.map((r, j) => (j === i ? { ...r, ...p } : r)));
          const valid = isLoopbackUrl(row.url) && isPointer(row.pointer);
          const sample = rowValues[dataKey(row.url, row.pointer)] ?? SAMPLE_VALUE;
          return (
            <div key={i} className="data-row-edit">
              <div className="data-row-fields">
                <input
                  type="text"
                  value={row.label}
                  maxLength={8}
                  placeholder={t("data.rowLabel")}
                  onChange={(e) => patch({ label: e.target.value })}
                />
                <input
                  type="text"
                  value={row.unit ?? ""}
                  maxLength={8}
                  placeholder={t("data.unit")}
                  onChange={(e) => patch({ unit: e.target.value || undefined })}
                />
                <select
                  value={row.decimals ?? ""}
                  title={t("data.decimals")}
                  onChange={(e) => patch({ decimals: e.target.value === "" ? undefined : Number(e.target.value) })}
                >
                  <option value="">{t("data.decimalsAuto")}</option>
                  {DIGITS.map((d) => (
                    <option key={d} value={d}>
                      {sample.toLocaleString(language, { minimumFractionDigits: d, maximumFractionDigits: d })}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  className="icon-btn"
                  title={t("data.removeRow")}
                  onClick={() => setRows(rows.filter((_, j) => j !== i))}
                >
                  <Trash2 size={14} />
                </button>
              </div>
              <div className="data-row-colors">
                <span className="data-row-colors-key">{t("data.rowColor")}</span>
                <ColorPicker
                  small
                  value={row.color}
                  defaultSwatch={{ color: textColor, title: t("data.rowColorDefault") }}
                  onChange={(c) => patch({ color: c ?? undefined })}
                />
              </div>
              {/* A row that no longer passes the address check always shows why */}
              {(advanced || !valid) && (
                <code className={`data-url ${valid ? "" : "data-error"}`}>
                  {row.url} {row.pointer}
                </code>
              )}
            </div>
          );
        })}
      </div>

      <div className="field-row">
        <label>{t("data.interval")}</label>
        <select
          value={action.intervalMs ?? DEFAULT_DATA_INTERVAL}
          onChange={(e) => update({ intervalMs: Number(e.target.value) })}
        >
          {DATA_INTERVALS.map((ms) => (
            <option key={ms} value={ms}>
              {t("data.seconds", { n: (ms / 1000).toLocaleString(language) })}
            </option>
          ))}
        </select>
      </div>
    </>
  );
};
