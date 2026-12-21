import { api } from "../lib/api";
import { WEB_PERKS } from "../lib/webPerks";

export const WEB_PERKS_FOOTNOTE =
  "福利规则与额度整理自公开页面，可能随官方活动调整，请以官网为准。";

interface Props {
  /** 统一走 App 的系统浏览器打开逻辑（带失败提示）；不传时直接调用 openExternal */
  onOpenWebsite?: (url: string) => void;
}

/** 网页福利详细卡片组：侧栏「网页福利」面板用 */
export function WebPerkCards({ onOpenWebsite }: Props) {
  const open = onOpenWebsite ?? ((url: string) => void api.openExternal(url));
  return (
    <>
      <div className="web-perks-grid">
        {WEB_PERKS.map((perk) => (
          <article
            key={perk.id}
            className="web-perk-card"
            style={{ ["--perk-accent" as string]: perk.accent }}
          >
            <header className="web-perk-head">
              <span className="web-perk-mark" aria-hidden="true">{perk.mark}</span>
              <span className="web-perk-title">
                <span className="web-perk-name-row">
                  <strong>{perk.name}</strong>
                  <span className="web-perk-tag">{perk.tag}</span>
                </span>
                <span className="web-perk-owner">{perk.owner}</span>
              </span>
            </header>
            <p className="web-perk-desc">{perk.description}</p>
            <dl className="web-perk-highlights">
              {perk.highlights.map((item) => (
                <div className="web-perk-highlight" key={item.label}>
                  <dt>{item.label}</dt>
                  <dd>{item.value}</dd>
                </div>
              ))}
            </dl>
            <div className="web-perk-models">
              <span className="web-perk-models-label">主流模型</span>
              <div className="web-perk-chips">
                {perk.models.map((model) => (
                  <span className="web-perk-chip" key={model}>{model}</span>
                ))}
              </div>
            </div>
            <a
              className="btn small web-perk-link"
              href={perk.url}
              target="_blank"
              rel="noreferrer"
              title={`打开 ${perk.name} 官网`}
              onClick={(event) => {
                event.preventDefault();
                open(perk.url);
              }}
            >
              前往官网 <span aria-hidden="true">↗</span>
            </a>
          </article>
        ))}
      </div>
      <p className="web-perks-footnote">{WEB_PERKS_FOOTNOTE}</p>
    </>
  );
}

/** 首页用：复用 agent 卡片的视觉结构（dash-agent-wrap / dash-agent / 官网角标） */
export function WebPerkHomeCards({ onOpenWebsite }: Props) {
  const open = onOpenWebsite ?? ((url: string) => void api.openExternal(url));
  return (
    <>
      {WEB_PERKS.map((perk) => (
        <div className="dash-agent-wrap" key={perk.id}>
          <button
            type="button"
            className="dash-agent web-perk-agent"
            style={{ ["--agent-accent" as string]: perk.accent }}
            title={`${perk.description}（点击打开官网）`}
            onClick={() => open(perk.url)}
          >
            <header className="dash-agent-head">
              <span className="side-mark web-perk-mark" aria-hidden="true">{perk.mark}</span>
              <span className="dash-agent-name">
                <strong>{perk.name}</strong>
                <span className="dash-agent-state dim">{perk.owner}</span>
              </span>
              <span className="dash-agent-count">{perk.tag}</span>
            </header>
            <div className="dash-agent-stats">
              {perk.highlights.slice(0, 2).map((item) => (
                <span className="dash-agent-stat" key={item.label}>
                  <i>{item.label}</i>
                  <b>{item.value}</b>
                </span>
              ))}
            </div>
            <div className="dash-agent-welfare web-perk-footer">
              {perk.highlights.slice(2).map((item) => (
                <div className="web-perk-footer-row" key={item.label}>
                  <span className="welfare-amount">{item.label}</span>
                  <span className="welfare-note">{item.value}</span>
                </div>
              ))}
              <div className="web-perk-footer-row">
                <span className="welfare-amount">主流模型</span>
                <span className="welfare-note">{perk.models.join(" · ")}</span>
              </div>
            </div>
          </button>
          <a
            className="dash-agent-site"
            href={perk.url}
            target="_blank"
            rel="noreferrer"
            title={`打开 ${perk.name} 官网`}
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
              open(perk.url);
            }}
          >
            官网 ↗
          </a>
        </div>
      ))}
    </>
  );
}

/** 侧栏「网页福利」独立面板 */
export default function WebPerksPanel({ onOpenWebsite }: Props) {
  return (
    <section className="panel web-perks-panel">
      <header className="panel-head">
        <div className="panel-title">
          <span className="panel-mark web-perks-panel-mark" aria-hidden="true">
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
              <rect x="3" y="8" width="18" height="13" rx="2" />
              <path d="M12 8v13" />
              <path d="M3 12h18" />
              <path d="M12 8C10.5 5 7 4.5 7 6.8 7 8 9.5 8 12 8z" />
              <path d="M12 8c1.5-3 5-3.5 5-1.2 0 1.2-2.5 1.2-5 1.2z" />
            </svg>
          </span>
          <div>
            <h2>网页福利</h2>
            <p className="web-perks-intro">网页注册或领取的免费 API 福利，点击跳转官网自行使用</p>
          </div>
        </div>
      </header>
      <WebPerkCards onOpenWebsite={onOpenWebsite} />
    </section>
  );
}
