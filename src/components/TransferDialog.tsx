import { useEffect, useId, useRef, useState } from "react";
import { api } from "../lib/api";
import type { ExportOutcome, ImportOutcome, ImportPreview } from "../lib/types";

type Mode = "export" | "import";

interface Props {
  mode: Mode;
  onClose: () => void;
  /** 导入成功后通知外层刷新账号列表 */
  onImported?: () => void;
}

const PLATFORM_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "", label: "自动识别（CheckinBox / cockpit 迁移包）" },
  { value: "workbuddy", label: "单平台导出 → WorkBuddy" },
  { value: "minimax", label: "单平台导出 → MiniMax Code" },
  { value: "qoder", label: "单平台导出 → Qoder CN" },
  { value: "zcode", label: "单平台导出 → ZCode" },
  { value: "trae", label: "单平台导出 → Trae CN" },
];

/**
 * 账号迁移对话框：导出 / 导入两步走。
 *
 * 安全约定（对应 docs/account-transfer.md）：
 * - 导出默认**必须**设口令（PBKDF2 + AES-256-GCM）；明文导出要勾两次确认；
 * - 导入先预览（谁会进来、谁需要重新授权、谁已存在），确认后才写库；
 * - Trae 这类设备绑定账号只保留身份，导入时会列进「需重新授权」，不造假登录态。
 */
export default function TransferDialog({ mode, onClose, onImported }: Props) {
  const ref = useRef<HTMLDialogElement | null>(null);
  const titleId = useId();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // 导出状态
  const [passphrase, setPassphrase] = useState("");
  const [plaintext, setPlaintext] = useState(false);
  const [plaintextConfirmed, setPlaintextConfirmed] = useState(false);
  const [cockpit, setCockpit] = useState(false);
  const [cockpitConfirmed, setCockpitConfirmed] = useState(false);
  const [exportResult, setExportResult] = useState<ExportOutcome | null>(null);

  // 导入状态
  const [path, setPath] = useState<string | null>(null);
  const [platform, setPlatform] = useState("");
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [overwrite, setOverwrite] = useState(false);
  const [importResult, setImportResult] = useState<ImportOutcome | null>(null);

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    element.showModal();
    const onCancel = (event: Event) => {
      event.preventDefault();
      onClose();
    };
    element.addEventListener("cancel", onCancel);
    return () => element.removeEventListener("cancel", onCancel);
  }, [onClose]);

  const runExport = async () => {
    setError(null);
    // 先让用户选保存位置：取消就整体放弃，不产生任何文件
    let target: string | null = null;
    try {
      target = await api.pickTransferSavePath(plaintext, cockpit);
    } catch (cause) {
      setError(String(cause));
      return;
    }
    if (!target) return;
    setBusy(true);
    try {
      const result = await api.exportAccounts(
        target,
        passphrase.trim() ? passphrase.trim() : null,
        plaintext,
        cockpit,
      );
      setExportResult(result);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };

  const chooseFile = async () => {
    setError(null);
    try {
      const picked = await api.pickTransferFile();
      if (!picked) return;
      setPath(picked);
      setPreview(null);
      setImportResult(null);
      // 先按当前口令试解析：cockpit 包没有密码也能读，加密包会提示需要密码
      await loadPreview(picked, passphrase, platform);
    } catch (cause) {
      setError(String(cause));
    }
  };

  const loadPreview = async (file: string, pass: string, selectedPlatform = platform) => {
    setBusy(true);
    setError(null);
    try {
      const result = await api.previewAccountsImport(
        file,
        pass.trim() || null,
        selectedPlatform || null,
      );
      setPreview(result);
    } catch (cause) {
      setError(String(cause));
      setPreview(null);
    } finally {
      setBusy(false);
    }
  };

  const runImport = async () => {
    if (!path) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.importAccounts(path, passphrase.trim() || null, overwrite, platform || null);
      setImportResult(result);
      onImported?.();
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };

  const importable = preview?.entries.filter((entry) => !entry.requiresReauth) ?? [];
  const reauthCount = preview?.entries.filter((entry) => entry.requiresReauth).length ?? 0;

  return (
    <dialog ref={ref} className="transfer-dialog" aria-labelledby={titleId}>
      <header className="transfer-head">
        <h3 id={titleId}>{mode === "export" ? "导出账号" : "导入账号"}</h3>
        <button className="btn small ghost" onClick={onClose} aria-label="关闭">
          ✕
        </button>
      </header>

      {mode === "export" ? (
        <div className="transfer-body">
          <p className="set-hint">
            导出的文件可以拿到另一台电脑导入。
            {cockpit
              ? "当前选的是 cockpit 兼容格式：它只认明文，所以没有密码这一步。"
              : "默认用口令加密（PBKDF2 21 万轮 + AES-256-GCM），换机器时输入同一口令即可。"}
            Trae CN 的令牌按设备绑定，只会导出账号身份，导入后需重新授权。
          </p>
          {!cockpit && (
            <label className="transfer-field">
              <span>导出密码（只用于 CheckinBox 原生格式）</span>
              <input
                type="password"
                value={passphrase}
                onChange={(event) => setPassphrase(event.target.value)}
                placeholder="至少 6 位，换电脑导入时要输入同一个"
                disabled={plaintext}
              />
            </label>
          )}
          <label className="transfer-check">
            <input
              type="checkbox"
              checked={cockpit}
              onChange={(event) => {
                setCockpit(event.target.checked);
                if (!event.target.checked) setCockpitConfirmed(false);
              }}
            />
            <span>
              兼容 cockpit-tools 格式（支持 WorkBuddy / MiniMax Code / Qoder CN / ZCode；Trae CN 设备绑定、CodeArts / 豆包 / 妙手 Cockpit 无对应平台，均不会写入）
            </span>
          </label>
          {cockpit && (
            <>
              <p className="transfer-warn">
                cockpit 格式不支持加密（对方工具只认明文 JSON）：这个文件里是可直接登录的明文令牌，
                只在两台自己的电脑之间传，用完就删。请在 Cockpit Tools 的「设置 → 数据管理 → 数据导入」中导入此文件（不要在单平台页面导入）。
              </p>
              <label className="transfer-check">
                <input
                  type="checkbox"
                  checked={cockpitConfirmed}
                  onChange={(event) => setCockpitConfirmed(event.target.checked)}
                />
                <span className="warn">我知道这是明文文件，用完会立即删除</span>
              </label>
            </>
          )}
          {!cockpit && (
            <>
              <label className="transfer-check">
                <input
                  type="checkbox"
                  checked={plaintext}
                  onChange={(event) => {
                    setPlaintext(event.target.checked);
                    if (!event.target.checked) setPlaintextConfirmed(false);
                  }}
                />
                <span className="warn">不加密导出（明文令牌，任何拿到文件的人都能登录你的账号）</span>
              </label>
              {plaintext && (
                <label className="transfer-check">
                  <input
                    type="checkbox"
                    checked={plaintextConfirmed}
                    onChange={(event) => setPlaintextConfirmed(event.target.checked)}
                  />
                  <span className="warn">我确认明文导出的风险，文件用完会立即删除</span>
                </label>
              )}
            </>
          )}
          {error && <p className="transfer-error">{error}</p>}
          {exportResult && (
            <div className="transfer-result">
              <p>
                已导出 <b>{exportResult.accounts}</b> 个账号
                {exportResult.encrypted ? "（口令加密）" : "（明文）"}：
              </p>
              <code>{exportResult.path}</code>
              {exportResult.warnings.map((warning) => (
                <p key={warning} className="transfer-warn">
                  {warning}
                </p>
              ))}
            </div>
          )}
          <footer className="transfer-foot">
            <button
              className="btn primary"
              onClick={runExport}
              disabled={
                busy ||
                (cockpit
                  ? !cockpitConfirmed
                  : plaintext
                    ? !plaintextConfirmed
                    : passphrase.trim().length < 6)
              }
            >
              {busy ? "导出中…" : "导出到文件"}
            </button>
            <button className="btn" onClick={onClose}>
              关闭
            </button>
          </footer>
        </div>
      ) : (
        <div className="transfer-body">
          <p className="set-hint">
            支持 CheckinBox 迁移包（口令加密 / 明文）以及 cockpit-tools 的数据备份包、账号迁移包与单平台导出 JSON —— 后者是明文，
            <strong>不需要密码</strong>
            。导入前会自动给账号池留一份快照；设备绑定的账号（Trae）只保留身份，需在新机器重新授权。
          </p>
          <label className="transfer-field">
            <span>文件</span>
            <div className="transfer-file">
              <input readOnly value={path ?? ""} placeholder="还没选择文件" />
              <button className="btn small" onClick={chooseFile} disabled={busy}>
                选择…
              </button>
            </div>
          </label>
          <label className="transfer-field">
            <span>密码</span>
            <input
              type="password"
              value={passphrase}
              onChange={(event) => setPassphrase(event.target.value)}
              placeholder="加密包需要导出时设置的密码"
            />
          </label>
          <label className="transfer-field">
            <span>平台</span>
            <select
              value={platform}
              onChange={(event) => {
                const next = event.target.value;
                setPlatform(next);
                if (path) {
                  void loadPreview(path, passphrase, next);
                }
              }}
            >
              {PLATFORM_OPTIONS.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          </label>
          <div className="transfer-actions">
            <button
              className="btn small"
              onClick={() => {
                if (path) void loadPreview(path, passphrase, platform);
              }}
              disabled={busy || !path}
            >
              解析预览
            </button>
            {preview && (
              <span className="set-hint">
                格式 <b>{preview.format}</b> · 共 {preview.entries.length} 条
                {reauthCount > 0 ? ` · ${reauthCount} 条需重新授权` : ""}
              </span>
            )}
          </div>
          {preview && preview.entries.length > 0 && (
            <div className="transfer-list">
              {preview.entries.map((entry, index) => (
                <div
                  key={`${entry.provider}:${entry.label}:${index}`}
                  className={`transfer-item ${entry.requiresReauth ? "muted" : ""}`}
                >
                  <span className="transfer-item-label">{entry.label}</span>
                  <span className="transfer-item-provider">{entry.providerName}</span>
                  <span
                    className={`transfer-item-status ${entry.requiresReauth || entry.expired || !entry.hasToken ? "warn" : ""}`}
                    title={
                      entry.requiresReauth
                        ? entry.note ?? "该账号需要在新机器重新授权"
                        : !entry.hasToken
                          ? "文件里没有可用令牌，导入后也无法使用"
                          : entry.expired
                            ? "令牌已过期，导入后会先走刷新"
                            : "令牌齐全"
                    }
                  >
                    {entry.requiresReauth
                      ? "需重新授权"
                      : !entry.hasToken
                        ? "无令牌"
                        : entry.expired
                          ? "已过期"
                          : entry.exists
                            ? overwrite
                              ? "将覆盖"
                              : "已存在（跳过）"
                            : "可导入"}
                  </span>
                </div>
              ))}
            </div>
          )}
          {preview && importable.length > 0 && (
            <label className="transfer-check">
              <input
                type="checkbox"
                checked={overwrite}
                onChange={(event) => setOverwrite(event.target.checked)}
              />
              <span>覆盖账号池里已存在的账号凭据（默认跳过，保留本机较新的令牌）</span>
            </label>
          )}
          {preview?.warnings.map((warning) => (
            <p key={warning} className="transfer-warn">
              {warning}
            </p>
          ))}
          {error && <p className="transfer-error">{error}</p>}
          {importResult && (
            <div className="transfer-result">
              <p>
                导入完成：新增 <b>{importResult.imported}</b> 个，跳过 {importResult.skipped} 个
                {importResult.requiresReauth.length > 0
                  ? `，${importResult.requiresReauth.length} 个需重新授权`
                  : ""}
                。
              </p>
              {importResult.requiresReauth.map((item) => (
                <p key={item} className="transfer-warn">
                  {item}
                </p>
              ))}
              {importResult.failed.map((item) => (
                <p key={item} className="transfer-error">
                  {item}
                </p>
              ))}
              {importResult.snapshot && (
                <p className="set-hint">导入前快照：{importResult.snapshot}</p>
              )}
            </div>
          )}
          <footer className="transfer-foot">
            <button
              className="btn primary"
              onClick={runImport}
              disabled={busy || !preview || preview.entries.length === 0}
            >
              {busy ? "导入中…" : "开始导入"}
            </button>
            <button className="btn" onClick={onClose}>
              关闭
            </button>
          </footer>
        </div>
      )}
    </dialog>
  );
}
