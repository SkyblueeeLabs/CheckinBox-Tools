import { useEffect, useState } from "react";
import {
  accountPrimaryName,
  type AccountView,
  type AutoSwitchConfig,
  type AutoSwitchRuntimeView,
} from "../lib/types";
import { fmtQuotaAmount } from "../lib/api";

interface Props {
  providerId: string;
  providerName: string;
  config: AutoSwitchConfig;
  runtime?: AutoSwitchRuntimeView;
  accounts: AccountView[];
  chatSyncEnabled?: boolean;
  busy?: boolean;
  /** 嵌入合并快捷条（如 WorkBuddy 与派猫同行展示）时去掉独立外框与冗余摘要 */
  inline?: boolean;
  onChange: (next: AutoSwitchConfig) => void;
  onResume?: () => void;
}

/** 开启自动切号前必须让用户确认的三条风险 */
const RISK_ITEMS = [
  "触发时会关闭并重启客户端，可能打断正在进行的 AI 对话或终端任务；",
  "仅按后台定时同步的积分余额判断，不探测客户端当前是否在生成中；",
  "仅在会话可同步或本机共享的平台生效（macOS Trae 与妙手不提供）。",
];

const COUNTDOWN_MIN = 5;
const COUNTDOWN_MAX = 120;

function parseIntSafe(raw: string): number | null {
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) ? n : null;
}

export default function AutoSwitchBar({
  providerId,
  providerName,
  config,
  runtime,
  accounts,
  chatSyncEnabled,
  busy,
  inline = false,
  onChange,
  onResume,
}: Props) {
  const [riskOpen, setRiskOpen] = useState(false);
  const [optionsOpen, setOptionsOpen] = useState(false);
  const [thresholdDraft, setThresholdDraft] = useState(String(config.threshold));
  const [draft, setDraft] = useState<AutoSwitchConfig>(config);
  const [optionsThreshold, setOptionsThreshold] = useState(String(config.threshold));

  // 外部配置变了（例如后端回填）就把输入框拉回最新值
  useEffect(() => {
    setThresholdDraft(String(config.threshold));
  }, [config.threshold]);

  const commitThreshold = () => {
    const parsed = parseIntSafe(thresholdDraft);
    if (parsed === null || parsed < 0) {
      setThresholdDraft(String(config.threshold));
      return;
    }
    if (parsed !== config.threshold) {
      onChange({ ...config, threshold: parsed });
    }
  };

  const handleToggle = (checked: boolean) => {
    // 第一次开启要先弹风险确认；已确认过就直接切换
    if (checked && !config.riskAcknowledged) {
      setRiskOpen(true);
      return;
    }
    onChange({ ...config, enabled: checked });
  };

  const openOptions = () => {
    setDraft(config);
    setOptionsThreshold(String(config.threshold));
    setOptionsOpen(true);
  };

  const toggleAccount = (accountId: string, checked: boolean) => {
    setDraft((prev) => {
      const ids = checked
        ? prev.selectedAccountIds.includes(accountId)
          ? prev.selectedAccountIds
          : [...prev.selectedAccountIds, accountId]
        : prev.selectedAccountIds.filter((id) => id !== accountId);
      return { ...prev, selectedAccountIds: ids };
    });
  };

  const saveOptions = () => {
    const parsed = parseIntSafe(optionsThreshold);
    const threshold = parsed === null || parsed < 0 ? 0 : parsed;
    const countdownSecs = Math.min(
      COUNTDOWN_MAX,
      Math.max(COUNTDOWN_MIN, draft.countdownSecs)
    );
    onChange({
      ...draft,
      threshold,
      countdownSecs,
      selectedAccountIds: [...draft.selectedAccountIds],
    });
    setOptionsOpen(false);
  };

  const summary = (() => {
    if (runtime?.pausedReason) {
      return `已暂停：${runtime.pausedReason}`;
    }
    if (providerId === "workbuddy" && chatSyncEnabled === false) {
      return "需先在设置中开启「换号同步聊天记录」才可生效";
    }
    if (!config.enabled) {
      return `余额低于 ${config.threshold} 积分时自动切换可用账号`;
    }
    const runningText =
      config.runningMode === "countdown" ? `倒计时 ${config.countdownSecs}s` : "立即切换";
    const orderText =
      config.order === "expiringFirst" ? "临近到期优先" : "剩余最多优先";
    const scopeText =
      config.accountScope === "selected"
        ? ` · 已选 ${config.selectedAccountIds.length} 个账号`
        : "";
    return `低于 ${config.threshold} 积分 · ${runningText} · ${orderText}${scopeText}`;
  })();

  const showSummaryText =
    !inline ||
    Boolean(runtime?.pausedReason) ||
    (providerId === "workbuddy" && chatSyncEnabled === false);

  return (
    <div
      className={`auto-switch-bar ${inline ? "is-inline" : ""}`}
      role="region"
      aria-label={`${providerName} 自动切号`}
    >
      <div className="auto-switch-main" title={summary}>
        <span className="auto-switch-title">自动切号</span>
        {showSummaryText && (
          <span className="auto-switch-summary">
            {summary}
            {runtime?.pausedReason ? (
              <button
                type="button"
                className="auto-switch-resume-btn"
                onClick={onResume}
                disabled={busy}
              >
                恢复
              </button>
            ) : null}
          </span>
        )}
      </div>
      <div className="auto-switch-actions">
        <label className="auto-switch-threshold">
          <span>低于</span>
          <input
            type="number"
            min={0}
            max={999999}
            aria-label={`${providerName} 自动切号阈值`}
            value={thresholdDraft}
            onChange={(e) => setThresholdDraft(e.target.value)}
            onBlur={commitThreshold}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitThreshold();
            }}
            disabled={busy}
          />
          <span>积分</span>
        </label>
        <label className="switch">
          <input
            type="checkbox"
            checked={config.enabled}
            disabled={busy}
            onChange={(e) => handleToggle(e.target.checked)}
          />
          <span>自动切号</span>
        </label>
        <button
          type="button"
          className="btn small auto-switch-opts-btn"
          disabled={busy}
          onClick={openOptions}
        >
          选项
        </button>
      </div>

      {riskOpen ? (
        <div className="auto-switch-modal-backdrop">
          <div
            role="dialog"
            aria-modal="true"
            aria-label="开启自动切号风险提示"
            className="auto-switch-dialog"
          >
            <h3>开启自动切号风险提示</h3>
            <ul className="auto-switch-risk-list">
              {RISK_ITEMS.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
            <div className="auto-switch-dialog-footer">
              <button
                type="button"
                className="btn small"
                onClick={() => setRiskOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="btn small primary"
                onClick={() => {
                  setRiskOpen(false);
                  onChange({ ...config, enabled: true, riskAcknowledged: true });
                }}
              >
                已知晓风险并开启
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {optionsOpen ? (
        <div className="auto-switch-modal-backdrop">
          <div
            role="dialog"
            aria-modal="true"
            aria-label={`${providerName} 自动切号选项`}
            className="auto-switch-dialog"
          >
            <h3>自动切号选项</h3>

            <section className="auto-switch-option-group">
              <h4>触发阈值（积分）</h4>
              <input
                type="number"
                min={0}
                max={999999}
                aria-label="选项触发阈值"
                value={optionsThreshold}
                onChange={(e) => setOptionsThreshold(e.target.value)}
              />
            </section>

            <section className="auto-switch-option-group">
              <h4>客户端运行中</h4>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-running-mode"
                  checked={draft.runningMode === "countdown"}
                  onChange={() => setDraft({ ...draft, runningMode: "countdown" })}
                />
                <span>倒计时后切换（可取消）</span>
              </label>
              {draft.runningMode === "countdown" ? (
                <>
                  <label className="auto-switch-inline-field">
                    <input
                      type="number"
                      min={COUNTDOWN_MIN}
                      max={COUNTDOWN_MAX}
                      aria-label="倒计时秒数"
                      value={draft.countdownSecs}
                      onChange={(e) => {
                        const parsed = parseIntSafe(e.target.value);
                        setDraft({
                          ...draft,
                          countdownSecs: parsed === null ? draft.countdownSecs : parsed,
                        });
                      }}
                    />
                    <span>秒（5–120 秒）</span>
                  </label>
                  <span className="auto-switch-hint">
                    触发时会自动拉起窗口并发送桌面提醒；若开启了轻量模式，冷启重建窗口时会自动补足等待并至少保留 30 秒倒计时
                  </span>
                </>
              ) : null}
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-running-mode"
                  checked={draft.runningMode === "immediate"}
                  onChange={() => setDraft({ ...draft, runningMode: "immediate" })}
                />
                <span>无人值守立即切换</span>
              </label>
            </section>

            <section className="auto-switch-option-group">
              <h4>客户端未运行时</h4>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-offline-mode"
                  checked={draft.offlineMode === "silentWrite"}
                  disabled={providerId === "trae"}
                  onChange={() => setDraft({ ...draft, offlineMode: "silentWrite" })}
                />
                <span>静默写入登录态，不自动启动</span>
              </label>
              {providerId === "trae" ? (
                <span className="auto-switch-hint">
                  Trae Windows 需运行中读取会话密钥，未运行时自动跳过
                </span>
              ) : null}
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-offline-mode"
                  checked={draft.offlineMode === "skip"}
                  onChange={() => setDraft({ ...draft, offlineMode: "skip" })}
                />
                <span>跳过，等运行时再切</span>
              </label>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-offline-mode"
                  checked={draft.offlineMode === "switchAndLaunch"}
                  onChange={() => setDraft({ ...draft, offlineMode: "switchAndLaunch" })}
                />
                <span>写入并启动客户端</span>
              </label>
            </section>

            <section className="auto-switch-option-group">
              <h4>候选账号排序</h4>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-order"
                  checked={draft.order === "remainingDesc"}
                  onChange={() => setDraft({ ...draft, order: "remainingDesc" })}
                />
                <span>剩余积分最多优先</span>
              </label>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-order"
                  checked={draft.order === "expiringFirst"}
                  onChange={() => setDraft({ ...draft, order: "expiringFirst" })}
                />
                <span>临近到期积分优先</span>
              </label>
            </section>

            <section className="auto-switch-option-group">
              <h4>参与轮换的账号范围</h4>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-account-scope"
                  checked={draft.accountScope === "all"}
                  onChange={() => setDraft({ ...draft, accountScope: "all" })}
                />
                <span>全部可用账号</span>
              </label>
              <label className="auto-switch-radio">
                <input
                  type="radio"
                  name="auto-switch-account-scope"
                  checked={draft.accountScope === "selected"}
                  onChange={() => setDraft({ ...draft, accountScope: "selected" })}
                />
                <span>仅勾选的账号</span>
              </label>
              {draft.accountScope === "selected" ? (
                <div className="auto-switch-account-list">
                  {accounts.map((a) => (
                    <label className="auto-switch-account-item" key={a.account.id}>
                      <input
                        type="checkbox"
                        checked={draft.selectedAccountIds.includes(a.account.id)}
                        onChange={(e) => toggleAccount(a.account.id, e.target.checked)}
                      />
                      <span className="auto-switch-account-name">
                        {accountPrimaryName(a.account.label, a.remark)}
                      </span>
                      <span className="auto-switch-account-quota">
                        {a.quota
                          ? fmtQuotaAmount(a.quota.totalRemaining, providerId)
                          : "—"}
                      </span>
                    </label>
                  ))}
                </div>
              ) : null}
            </section>

            <div className="auto-switch-dialog-footer">
              <button
                type="button"
                className="btn small"
                onClick={() => setOptionsOpen(false)}
              >
                取消
              </button>
              <button
                type="button"
                className="btn small primary"
                onClick={saveOptions}
              >
                保存选项
              </button>
            </div>
          </div>
        </div>
      ) : null}
    </div>
  );
}
