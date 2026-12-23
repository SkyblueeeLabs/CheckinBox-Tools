import { fmtQuotaAmount } from "../lib/api";
import type { AutoSwitchCountdownEvent } from "../lib/types";

interface Props {
  event: AutoSwitchCountdownEvent | null;
  onCancel: (providerId: string, countdownId: string) => void;
  onConfirmNow: (providerId: string, countdownId: string) => void;
}

export default function AutoSwitchCountdown({ event, onCancel, onConfirmNow }: Props) {
  if (!event || event.phase !== "active" || event.secondsLeft <= 0) return null;

  return (
    <div className="auto-switch-countdown" role="alertdialog" aria-label="自动切号倒计时">
      <h3 className="auto-switch-countdown-title">
        {event.providerName} 余额低于阈值
      </h3>
      <p className="auto-switch-countdown-body">
        {event.fromLabel}（剩余 {fmtQuotaAmount(event.fromRemaining, event.providerId)}{" "}
        &lt; {event.threshold}），将在 {event.secondsLeft} 秒后自动切换至 {event.toLabel}（剩余{" "}
        {fmtQuotaAmount(event.toRemaining, event.providerId)}）
      </p>
      <div className="auto-switch-countdown-actions">
        <button
          type="button"
          className="btn small"
          onClick={() => onCancel(event.providerId, event.countdownId)}
        >
          取消本次
        </button>
        <button
          type="button"
          className="btn small primary"
          onClick={() => onConfirmNow(event.providerId, event.countdownId)}
        >
          立即切换
        </button>
      </div>
    </div>
  );
}
