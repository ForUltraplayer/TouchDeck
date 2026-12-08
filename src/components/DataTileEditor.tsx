/**
 * @file DataTileEditor.tsx
 * @brief Editor section of a hardware tile on a data source (the source card is picked by the
 *        button editor). Data tab: the connection state in one line over a fold with what to
 *        install, where to get it, how to set it up, the address, firewall and login; the sensor
 *        list with search, type filter and device tabs counting the picks (also shown over the
 *        whole editor card for a long list) and manual URL entry. Shown items tab: the rows, moved
 *        by dragging their handle or with up and down buttons, with their digits and a color
 *        popover, and the refresh interval. Both tabs show the review of an imported tile's URLs.
 */
import React, { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  ChevronDown,
  ChevronRight,
  ChevronUp,
  ExternalLink,
  GripVertical,
  Maximize2,
  Plus,
  RefreshCw,
  ShieldBan,
  ShieldOff,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import { api } from "../api";
import { ColorPopover } from "./ColorPicker";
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
  moveItem,
  originOf,
  OTHER_DEVICE,
  pickedPerDevice,
  portOf,
  rowFromItem,
  rowsToRead,
  type DataCredentialInfo,
  type DataRow,
  type DataSourceDef,
  type DataStatus,
  type DataValueState,
  type DataWidget,
  type FirewallStatus,
  type SourceItem,
  type SourceProbe,
} from "../dataTile";
import type { EditorTab } from "../editorTabs";
import { isTKey, useI18n, type TKey } from "../i18n";
import { keepEnter } from "../keepEnter";
import { autoMetricKindOfRow, DEFAULT_TITLE_COLOR, STATE_COLORS } from "../metricColor";
import { DATA_STATUS_KEYS } from "./DataTileBody";

interface Props {
  action: DataWidget;
  onChange: (next: DataWidget) => void;
  // Built-in data sources, and the one picked (MANUAL_SOURCE for typed URLs)
  sources: DataSourceDef[];
  mode: string;
  // Editor tab shown: the data part and the rows part are hidden, not unmounted, on other tabs
  tab: EditorTab;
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

const StatusBadge: React.FC<{ status: DataStatus }> = ({ status }) => {
  const { t } = useI18n();
  return <span className={`data-status data-status-${status}`}>{t(DATA_STATUS_KEYS[status])}</span>;
};

export const DataTileEditor: React.FC<Props> = ({ action, onChange, sources, mode, tab }) => {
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
  // Connection setup fold; null follows the check: folded once it is OK or while one is on its way
  const [setupOpen, setSetupOpen] = useState<boolean | null>(null);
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
  // Current number of each row, for the digits choice. Each row is asked once, a failed one too;
  // on a tile under review only rows added since the editor opened (the ones it had then: held).
  const [rowValues, setRowValues] = useState<Record<string, number>>({});
  const askedRows = useRef(new Set<string>());
  const [heldRows] = useState(() => new Set(rows.map((r) => dataKey(r.url, r.pointer))));
  // A row dragged by its handle: where it started, where it would land, how far the pointer moved
  const [drag, setDrag] = useState<{ from: number; to: number; dy: number; startY: number; pointerId: number } | null>(
    null
  );
  const rowList = useRef<HTMLDivElement>(null);
  const browserBox = useRef<HTMLDivElement>(null);
  const anchor = useRef<HTMLSpanElement>(null);
  const expandButton = useRef<HTMLButtonElement>(null);
  const pickerBox = useRef<HTMLDivElement>(null);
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

  // Same rule as the tile: an imported tile under review sends nothing for the addresses it came
  // with. The set of rows, not their order, starts a read: moving a row asks nothing.
  const rowSet = Array.from(new Set(rows.map((r) => dataKey(r.url, r.pointer)))).sort().join("\n");
  useEffect(() => {
    if (!allowed) return;
    rowsToRead(rows.slice(0, MAX_DATA_ROWS), askedRows.current, allowedAtOpen ? null : heldRows).forEach((r) => {
      const key = dataKey(r.url, r.pointer);
      askedRows.current.add(key);
      api
        .testDataUrl(r.url, r.pointer)
        .then(({ status, value }) => {
          if (status === "ok" && typeof value === "number") setRowValues((prev) => ({ ...prev, [key]: value }));
        })
        .catch(() => {});
    });
  }, [rowSet, allowed]);

  // A filter changed with the list scrolled past its top: show the list from its first group again
  useEffect(() => {
    const box = browserBox.current;
    const body = box?.closest(".modal-body");
    if (box && body && box.getBoundingClientRect().top < body.getBoundingClientRect().top) {
      box.scrollIntoView({ block: "start" });
    }
  }, [query, device, kind, showAll]);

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

  // Back (the picks made since it opened go) or done; focus returns to the button that opened it
  const closePicker = (keep: boolean) => {
    if (!keep) setRows(rowsBeforePicker);
    setPickerHost(null);
    requestAnimationFrame(() => expandButton.current?.focus());
  };

  // The picker covers the editor: focus moves into it, to the search box
  useEffect(() => {
    if (pickerHost) pickerBox.current?.querySelector<HTMLInputElement>(".data-picker-search input")?.focus();
  }, [pickerHost]);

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

  // Only the order of the rows array changes. An open color popover belongs to a row position,
  // so it is closed first.
  const moveRow = (from: number, to: number) => {
    rowList.current?.querySelectorAll<HTMLElement>(".color-popover:popover-open").forEach((p) => p.hidePopover());
    setRows(moveItem(rows, from, to));
  };

  // Up and down buttons; focus follows the moved row, onto its other button at either end
  const stepRow = (i: number, step: -1 | 1) => {
    moveRow(i, i + step);
    requestAnimationFrame(() => {
      const row = rowList.current?.children[i + step];
      const same = row?.querySelector<HTMLButtonElement>(`[data-move="${step < 0 ? "up" : "down"}"]`);
      const other = row?.querySelector<HTMLButtonElement>(`[data-move="${step < 0 ? "down" : "up"}"]`);
      (same && !same.disabled ? same : other)?.focus();
    });
  };

  // Where a dragged row lands: before the first other row whose middle is below the pointer, from
  // the layout (offsetTop ignores the dragged row's translate)
  const dropIndex = (from: number, clientY: number) => {
    const list = rowList.current;
    if (!list) return from;
    const y = clientY - list.getBoundingClientRect().top;
    const els = Array.from(list.children) as HTMLElement[];
    const before = els.findIndex((el, i) => i !== from && el.offsetTop + el.offsetHeight / 2 > y);
    const slot = before === -1 ? els.length : before;
    return slot > from ? slot - 1 : slot;
  };

  // Device tabs, filters and the list: on the data tab, or over the whole editor card for a long
  // list. Filtered only where it shows, not on every input of the other tabs.
  const renderBrowser = () => {
    const { shown, idle } = filterGroups(
      allGroups,
      { query, device, type: kind, showAll },
      (item) => pickedIndex(item) >= 0
    );
    const perDevice = pickedPerDevice(allGroups, (item) => pickedIndex(item) >= 0);
    return (
      <>
        <div className="data-browser-head">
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
                {key !== null && (perDevice[key] ?? 0) > 0 && <span className="editor-tab-badge">{perDevice[key]}</span>}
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
      </>
    );
  };
  const renderPicker = () => (
    <div
      ref={pickerBox}
      className="data-picker"
      role="dialog"
      aria-modal="true"
      aria-label={t("data.sensors")}
      // Esc goes back, as the back button does
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          closePicker(false);
        }
      }}
    >
      <div className="modal-header">
        <span>{t("data.pickerTitle", { n: rows.length, max: MAX_DATA_ROWS })}</span>
      </div>
      {renderBrowser()}
      <div className="modal-footer">
        <button type="button" className="btn-secondary" onClick={() => closePicker(false)}>
          {t("data.pickerBack")}
        </button>
        <button type="button" className="btn-primary" onClick={() => closePicker(true)}>
          {t("data.pickerDone")}
        </button>
      </div>
    </div>
  );
  const probeHint = probe ? HINT_KEYS[probe.status] : undefined;
  // Unfolded when the check failed, or when no check runs on its own (an imported tile under review)
  const setupShown = setupOpen ?? (probe ? probe.status !== "ok" : !allowedAtOpen);

  return (
    <>
      <span ref={anchor} hidden />
      {pickerHost && createPortal(renderPicker(), pickerHost)}
      {!allowedAtOpen && (tab === "data" || tab === "rows") && (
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

      <div className="editor-section" hidden={tab !== "data"}>
        {source && (
          <div className="data-source-box">
            <div className="data-conn-line">
              {probe ? (
                <StatusBadge status={probe.status} />
              ) : (
                <span className="data-status">{t(probing ? "data.status.pending" : "data.notChecked")}</span>
              )}
              <span className="data-conn-addr">{base}</span>
              {savedLogin && <span className="hint-text">{t("data.authLine")}</span>}
              <button
                type="button"
                className="btn-secondary data-conn-toggle"
                aria-expanded={setupShown}
                onClick={() => setSetupOpen(!setupShown)}
              >
                {t("data.connSetup")} {setupShown ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
              </button>
            </div>

            {setupShown && (
              <>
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
                  {probe && (probeHint || probe.message || probe.status === "auth") && (
                    <div className="data-probe">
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
              </>
            )}

            {probe?.status === "ok" && (
              <div className="field-row">
                <div className="data-rows-head">
                  <label>{t("data.pickerTitle", { n: rows.length, max: MAX_DATA_ROWS })}</label>
                  <button ref={expandButton} type="button" className="btn-secondary data-open-picker" onClick={openPicker}>
                    <Maximize2 size={13} /> {t("data.expandPicker")}
                  </button>
                </div>
                {/* Rendered on its own tab only: a long list need not follow every keystroke elsewhere */}
                {tab === "data" && !pickerHost && (
                  <div ref={browserBox} className="data-sensor-browser">
                    {renderBrowser()}
                  </div>
                )}
                <span className="hint-text">{t("data.pickedHint", { n: rows.length, max: MAX_DATA_ROWS })}</span>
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
            <div className="hint-text">{t("data.pickedHint", { n: rows.length, max: MAX_DATA_ROWS })}</div>
          </div>
        )}
      </div>

      <div className="editor-section" hidden={tab !== "rows"}>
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
              <span />
              <span>{t("data.rowLabel")}</span>
              <span>{t("data.unit")}</span>
              <span className="data-row-head-rest">{t("data.rowColor")}</span>
            </div>
          )}
          <div ref={rowList} className={`data-row-list ${drag ? "data-row-list-dragging" : ""}`}>
            {rows.map((row, i) => {
              const patch = (p: Partial<DataRow>) => setRows(rows.map((r, j) => (j === i ? { ...r, ...p } : r)));
              const valid = isLoopbackUrl(row.url) && isPointer(row.pointer);
              const sample = rowValues[dataKey(row.url, row.pointer)] ?? SAMPLE_VALUE;
              const lifted = drag?.from === i;
              // The drop line sits on the side of the target row the dragged row would take
              const drop =
                drag && drag.to !== drag.from && drag.to === i ? (drag.to < drag.from ? "before" : "after") : null;
              return (
                <div
                  key={i}
                  className={`data-row-edit ${lifted ? "data-row-lifted" : ""} ${drop ? `data-row-drop-${drop}` : ""}`}
                  style={lifted ? { translate: `0 ${drag.dy}px` } : undefined}
                >
                  <div className="data-row-fields">
                    <button
                      type="button"
                      className="data-row-grip"
                      title={t("data.dragRow")}
                      aria-label={t("data.dragRow")}
                      disabled={rows.length < 2}
                      onPointerDown={(e) => {
                        if (e.button !== 0 || drag) return;
                        e.currentTarget.setPointerCapture(e.pointerId);
                        setDrag({ from: i, to: i, dy: 0, startY: e.clientY, pointerId: e.pointerId });
                      }}
                      onPointerMove={(e) => {
                        if (drag?.pointerId !== e.pointerId) return;
                        setDrag({ ...drag, dy: e.clientY - drag.startY, to: dropIndex(drag.from, e.clientY) });
                      }}
                      onPointerUp={(e) => {
                        if (drag?.pointerId !== e.pointerId) return;
                        if (drag.to !== drag.from) moveRow(drag.from, drag.to);
                        setDrag(null);
                      }}
                      onPointerCancel={() => setDrag(null)}
                      onLostPointerCapture={() => setDrag(null)}
                      aria-keyshortcuts="ArrowUp ArrowDown"
                      onKeyDown={(e) => {
                        if (e.key === "Escape" && drag) {
                          e.preventDefault();
                          setDrag(null);
                        }
                        // Up and down arrows move the row a place, the focus staying on its handle
                        const step = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
                        if (step !== 0 && !drag && i + step >= 0 && i + step < rows.length) {
                          e.preventDefault();
                          moveRow(i, i + step);
                          requestAnimationFrame(() =>
                            rowList.current?.children[i + step]?.querySelector<HTMLButtonElement>(".data-row-grip")?.focus()
                          );
                        }
                      }}
                    >
                      <GripVertical size={14} />
                    </button>
                    <input
                      type="text"
                      value={row.label}
                      maxLength={24}
                      placeholder={t("data.rowLabel")}
                      onChange={(e) => patch({ label: e.target.value })}
                      onKeyDown={keepEnter}
                    />
                    <input
                      type="text"
                      value={row.unit ?? ""}
                      maxLength={8}
                      placeholder={t("data.unit")}
                      onChange={(e) => patch({ unit: e.target.value || undefined })}
                      onKeyDown={keepEnter}
                    />
                    <ColorPopover
                      title={t("data.rowColor")}
                      note={t("data.rowColorNote")}
                      value={row.color}
                      defaultSwatch={{ color: DEFAULT_TITLE_COLOR, title: t("data.rowColorDefault") }}
                      onChange={(c) => patch({ color: c ?? undefined })}
                    />
                    <button
                      type="button"
                      className="icon-btn"
                      data-move="up"
                      title={t("data.moveUp")}
                      aria-label={t("data.moveUp")}
                      disabled={i === 0}
                      onClick={() => stepRow(i, -1)}
                    >
                      <ChevronUp size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      data-move="down"
                      title={t("data.moveDown")}
                      aria-label={t("data.moveDown")}
                      disabled={i === rows.length - 1}
                      onClick={() => stepRow(i, 1)}
                    >
                      <ChevronDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      title={t("data.removeRow")}
                      onClick={() => setRows(rows.filter((_, j) => j !== i))}
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                  {/* Digits as value chips: each shows the row's current number (or a sample) at that many digits */}
                  <div className="data-row-colors">
                    <span className="data-row-colors-key">{t("data.decimals")}</span>
                    <div className="digit-chips" role="radiogroup" aria-label={t("data.decimals")}>
                      {/* A file may hold up to 20 digits; such a value keeps a chip of its own */}
                      {[...DIGITS, ...(row.decimals !== undefined && !DIGITS.includes(row.decimals) ? [row.decimals] : []), undefined].map((d) => (
                        <button
                          key={d ?? "auto"}
                          type="button"
                          role="radio"
                          aria-checked={row.decimals === d}
                          className={`digit-chip ${row.decimals === d ? "digit-chip-on" : ""}`}
                          onClick={() => patch({ decimals: d })}
                        >
                          {d === undefined
                            ? t("data.decimalsAuto")
                            : sample.toLocaleString(language, { minimumFractionDigits: d, maximumFractionDigits: d })}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="data-row-auto-color">
                    {autoMetricKindOfRow(row) !== null ? (
                      <>
                        <span className="state-dots" aria-hidden="true">
                          <span className="state-dot" style={{ backgroundColor: STATE_COLORS.normal }} />
                          <span className="state-dot" style={{ backgroundColor: STATE_COLORS.load }} />
                          <span className="state-dot" style={{ backgroundColor: STATE_COLORS.high }} />
                        </span>
                        <span>{t("data.valueColorAuto")}</span>
                      </>
                    ) : (
                      <>
                        <span className="state-dots" aria-hidden="true">
                          <span className="state-dot" style={{ backgroundColor: STATE_COLORS.neutral }} />
                        </span>
                        <span>{t("data.valueColorNeutral")}</span>
                      </>
                    )}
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
          {rows.length > 1 && <div className="hint-text">{t("data.rowsOrderHint")}</div>}
        </div>

        <div className="field-row">
          <label>{t("data.interval")}</label>
          <div className="digit-chips" role="radiogroup" aria-label={t("data.interval")}>
            {DATA_INTERVALS.map((ms) => {
              const on = (action.intervalMs ?? DEFAULT_DATA_INTERVAL) === ms;
              return (
                <button
                  key={ms}
                  type="button"
                  role="radio"
                  aria-checked={on}
                  className={`digit-chip ${on ? "digit-chip-on" : ""}`}
                  onClick={() => update({ intervalMs: ms })}
                >
                  {t("data.seconds", { n: (ms / 1000).toLocaleString(language) })}
                </button>
              );
            })}
          </div>
        </div>
      </div>
    </>
  );
};
