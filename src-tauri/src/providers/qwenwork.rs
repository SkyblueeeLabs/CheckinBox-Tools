//! 千问办公（QwenWorkCN）适配器。
//!
//! 产品标识：`qwenwork`，官网 `https://qwenwork.cn/`。
//!
//! 协议说明（综合开源项目 `xiao-hans/pi-provider-qwenwork` 与 `MoFeng2223/BrimDeck` 整理）：
//!   * **本机导入（纯只读，绝不代刷 `refresh_token`）**：
//!     桌面客户端登录态存于 `<roaming>/QwenWorkCN/auth-v2.dat`（兼容 `auth.dat`），
//!     与 Qoder 同源，采用 Chromium `v10` Electron `safeStorage` 加密
//!     （Windows 走 `Local State` + DPAPI，macOS 走钥匙串 `QwenWorkCN Safe Storage`）。
//!     注：服务端刷新接口会轮换 `refresh_token`，为避免顶掉桌面端登录态，
//!     本适配器只读消费客户端的实时 `token`，不主动轮换 `refresh_token`。
//!   * **纯 REST 只读额度接口**（`https://gateway.qwenwork.cn`，**无需 WASM 签名**）：
//!     - `GET /api/v1/adapter/user/account-context?include=user,plan,quota` — 账号、套餐与总剩余积分；
//!     - `GET /api/v1/adapter/user/wallets` — 个人号分桶余额（每日 / 每月 / 长期 / 即将到期钱包明细）；
//!     - `GET /api/v2/quota/usage` — 团队号成员与企业积分余额。
//!   * **无每日签到**：官方自 2026-11-01 起取消每日登录送积分，改为新人 300 积分 + 每月 1 号自动发 100 积分，
//!     因此采用 `ClaimMode::None`（仅查看额度）。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::core::os_crypt;
use crate::core::platform::appdata;
use crate::core::provider::{
    Account, AccountProfile, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditGroup,
    CreditItem, Provider, Quota, CREDIT_KIND_ADDON, CREDIT_KIND_BENEFIT, CREDIT_KIND_PLAN_BASE,
    CREDIT_KIND_PLAN_BONUS,
};

const DEFAULT_BASE_URL: &str = "https://gateway.qwenwork.cn";
const CONTEXT_PATH: &str = "/api/v1/adapter/user/account-context?include=user,plan,quota";
const WALLETS_PATH: &str = "/api/v1/adapter/user/wallets";
const TEAM_USAGE_PATH: &str = "/api/v2/quota/usage";
const APP_VERSION: &str = "1.0.5";
const APP_RELEASE_VERSION: &str = "1.0.5-26090806";
const APP_BUILD: &str = "26090806";

#[derive(Debug, Clone)]
struct LocalSignIn {
    token: String,
    api_origin: String,
    user_id: String,
    label: String,
    expires_at_ms: i64,
    enterprise_iam: bool,
}

pub struct QwenWorkProvider {
    http: reqwest::Client,
}

impl QwenWorkProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(format!("qoderwork/{APP_VERSION}"))
            .build()
            .unwrap_or_default();
        Self { http }
    }

    pub fn candidate_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(roaming) = appdata::roaming() {
            for name in ["QwenWorkCN", "QwenWork"] {
                roots.push(roaming.join(name));
            }
        }
        roots
    }

    fn read_local_signin() -> Option<LocalSignIn> {
        for root in Self::candidate_roots() {
            if !root.is_dir() {
                continue;
            }
            if let Some(found) = Self::read_signin_from_root(&root) {
                return Some(found);
            }
        }
        None
    }

    fn read_signin_from_root(root: &Path) -> Option<LocalSignIn> {
        let auth_path = ["auth-v2.dat", "auth.dat"]
            .iter()
            .map(|f| root.join(f))
            .find(|p| p.is_file())?;
        let raw = std::fs::read(&auth_path).ok()?;
        let local_state = root.join("Local State");
        let plain = if raw.starts_with(b"v10") {
            let key = os_crypt::read_key(&local_state).ok()?;
            os_crypt::decrypt(&key, &raw).ok()?
        } else {
            raw
        };
        let text = String::from_utf8(plain).ok()?;
        parse_signin_json(&text)
    }

    /// 优先取本机客户端同一账号的最新 token（客户端在运行期自动续期）。
    fn current_auth(account: &Account, cred: &Value) -> Result<(String, String)> {
        if let Some(local) = Self::read_local_signin() {
            if !local.enterprise_iam
                && !local.token.is_empty()
                && (!local.user_id.is_empty() && local.user_id == account.id)
            {
                return Ok((local.token, local.api_origin));
            }
        }
        let token = cred["token"]
            .as_str()
            .or_else(|| cred["access_token"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少千问办公登录令牌，请重新从本机导入"))?
            .to_string();
        let origin = cred["api_origin"]
            .as_str()
            .map(sanitize_origin)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Ok((token, origin))
    }

    fn build_headers(token: &str) -> Result<reqwest::header::HeaderMap> {
        let mut headers = reqwest::header::HeaderMap::new();
        let bearer = format!("Bearer {token}")
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("千问办公 token 含非法字符"))?;
        headers.insert(reqwest::header::AUTHORIZATION, bearer);
        headers.insert("x-qwenwork-version", APP_VERSION.parse().unwrap());
        headers.insert(
            "x-qwenwork-release-version",
            APP_RELEASE_VERSION.parse().unwrap(),
        );
        headers.insert("x-qwenwork-build", APP_BUILD.parse().unwrap());
        headers.insert(
            "x-qwenwork-platform",
            (if cfg!(target_os = "macos") {
                "darwin"
            } else {
                "win32"
            })
            .parse()
            .unwrap(),
        );
        headers.insert(
            "x-qwenwork-arch",
            (if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "x64"
            })
            .parse()
            .unwrap(),
        );
        headers.insert("x-qwenwork-channel", "stable".parse().unwrap());
        headers.insert(reqwest::header::ACCEPT, "application/json".parse().unwrap());
        Ok(headers)
    }

    async fn get_json(&self, origin: &str, path: &str, token: &str, action: &str) -> Result<Value> {
        let url = format!("{}{path}", origin.trim_end_matches('/'));
        let resp = self
            .http
            .get(&url)
            .headers(Self::build_headers(token)?)
            .send()
            .await
            .map_err(|e| anyhow!("{action}失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_qwenwork_response(status.as_u16(), &text, action)
    }
}

#[async_trait]
impl Provider for QwenWorkProvider {
    fn id(&self) -> &'static str {
        "qwenwork"
    }

    fn display_name(&self) -> &'static str {
        "千问办公"
    }

    fn accent(&self) -> &'static str {
        "#16b955"
    }

    fn docs_url(&self) -> &'static str {
        "https://help.aliyun.com/zh/qwenwork/personal-benefits"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::None
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(local) = Self::read_local_signin() else {
            return Ok(Vec::new());
        };
        if local.enterprise_iam {
            return Err(anyhow!(
                "当前千问办公登录为专属企业部署（premiumIam），暂不支持读取"
            ));
        }
        let mut uid = local.user_id.clone();
        let mut label = local.label.clone();

        if let Ok(ctx) = self
            .get_json(&local.api_origin, CONTEXT_PATH, &local.token, "核验千问办公账号")
            .await
        {
            let (ctx_uid, ctx_name) = parse_context_user(&ctx);
            if let Some(u) = ctx_uid {
                uid = u;
            }
            if let Some(n) = ctx_name {
                label = n;
            }
        }
        if uid.is_empty() {
            uid = hash_short(&local.token);
        }
        if label.is_empty() {
            label = format!("千问办公 {}", &uid[..uid.len().min(8)]);
        }

        let account = Account {
            id: uid.clone(),
            provider: "qwenwork".to_string(),
            label,
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "本机千问办公登录态".to_string(),
        };
        let cred = json!({
            "token": local.token,
            "uid": uid,
            "api_origin": local.api_origin,
            "expires_at_ms": local.expires_at_ms,
        });
        Ok(vec![(account, cred)])
    }

    async fn profile(&self, account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        let (token, origin) = Self::current_auth(account, cred)?;
        let Ok(ctx) = self
            .get_json(&origin, CONTEXT_PATH, &token, "读取千问办公资料")
            .await
        else {
            return Ok(None);
        };
        let (_, name) = parse_context_user(&ctx);
        Ok(name.map(|n| AccountProfile {
            name: Some(n),
            email: None,
            avatar: None,
        }))
    }

    async fn status(&self, _account: &Account, _cred: &Value) -> Result<CheckinStatus> {
        Ok(CheckinStatus {
            state: ClaimState::NotAvailable,
            points: 0,
            streak_days: 0,
            message: "千问办公无每日签到，每月 1 号自动发放 100 积分".to_string(),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        })
    }

    async fn claim(&self, _account: &Account, _cred: &Value) -> Result<ClaimOutcome> {
        Ok(ClaimOutcome {
            state: ClaimState::NotAvailable,
            points: 0,
            message: "千问办公无每日签到（每月 1 号自动发放 100 积分）".to_string(),
        })
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let (token, origin) = Self::current_auth(account, cred)?;
        let ctx = self
            .get_json(&origin, CONTEXT_PATH, &token, "查询千问办公额度")
            .await?;
        let now_ms = Utc::now().timestamp_millis();
        if is_team_context(&ctx) {
            if let Ok(usage) = self
                .get_json(&origin, TEAM_USAGE_PATH, &token, "查询千问办公团队额度")
                .await
            {
                if let Some(team_quota) = parse_team_quota(&ctx, &usage) {
                    return Ok(team_quota);
                }
            }
        }
        let wallets = self
            .get_json(&origin, WALLETS_PATH, &token, "查询千问办公积分钱包")
            .await
            .ok();
        Ok(parse_personal_quota(&ctx, wallets.as_ref(), now_ms))
    }
}

// ---------------------------------------------------------------------------
// 协议解析（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn hash_short(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    format!("{digest:x}")[..16].to_string()
}

fn sanitize_origin(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed == "https://gateway.qwenwork.cn" || trimmed == "https://gateway.qwenwork.ai" {
        trimmed.to_string()
    } else {
        DEFAULT_BASE_URL.to_string()
    }
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

fn parse_time_ms(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return if n <= 0 {
            0
        } else if n < 100_000_000_000 {
            n * 1000
        } else {
            n
        };
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return dt.timestamp_millis();
        }
        if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return date
                .and_hms_opt(0, 0, 0)
                .map(|dt| dt.and_utc().timestamp_millis())
                .unwrap_or(0);
        }
    }
    0
}

fn parse_signin_json(raw: &str) -> Option<LocalSignIn> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let token = v["token"]
        .as_str()
        .or_else(|| v["accessToken"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let api_origin = v["endpoints"]["apiOrigin"]
        .as_str()
        .map(sanitize_origin)
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let enterprise_iam = v["authRealm"].as_str() == Some("premiumIam");
    let expires_at_ms = parse_time_ms(&v["expiresAt"]);

    let user = &v["user"];
    let user_id = ["id", "uid", "userId"]
        .iter()
        .find_map(|k| {
            user[*k]
                .as_str()
                .map(str::to_string)
                .or_else(|| user[*k].as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default();
    let label = ["name", "nickname", "username", "email"]
        .iter()
        .find_map(|k| user[*k].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();

    Some(LocalSignIn {
        token,
        api_origin,
        user_id,
        label,
        expires_at_ms,
        enterprise_iam,
    })
}

fn check_qwenwork_response(status: u16, body_text: &str, action: &str) -> Result<Value> {
    if status == 401 || status == 403 {
        return Err(anyhow!(
            "千问办公登录态已过期（HTTP {status}），请打开千问办公客户端刷新后再同步"
        ));
    }
    let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err(anyhow!("{action}失败（HTTP {status}）"));
    }
    if let Some(code) = parsed["code"].as_str() {
        if !code.is_empty() && code != "ok" && code != "0" && code != "200" {
            let msg = parsed["msg"]
                .as_str()
                .or_else(|| parsed["message"].as_str())
                .unwrap_or(code);
            return Err(anyhow!("{action}失败：{msg}"));
        }
    }
    Ok(parsed)
}

fn context_data(ctx: &Value) -> &Value {
    ctx.get("data").filter(|d| d.is_object()).unwrap_or(ctx)
}

fn parse_context_user(ctx: &Value) -> (Option<String>, Option<String>) {
    let user = &context_data(ctx)["user"];
    let uid = ["id", "uid", "user_id"]
        .iter()
        .find_map(|k| {
            user[*k]
                .as_str()
                .map(str::to_string)
                .or_else(|| user[*k].as_i64().map(|n| n.to_string()))
        });
    let name = ["name", "nickname", "username", "email"]
        .iter()
        .find_map(|k| user[*k].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (uid, name)
}

fn is_team_context(ctx: &Value) -> bool {
    let data = context_data(ctx);
    data["plan"]["is_personal_version"].as_bool() == Some(false)
        || data["user"]["is_biz"].as_bool() == Some(true)
}

fn parse_personal_quota(ctx: &Value, wallets: Option<&Value>, now_ms: i64) -> Quota {
    let data = context_data(ctx);
    let quota = &data["quota"];
    let plan = &data["plan"];

    let remaining = json_f64(&quota["remaining"])
        .or_else(|| json_f64(&quota["remaining_quota"]))
        .or_else(|| json_f64(&quota["left"]))
        .unwrap_or(0.0)
        .max(0.0);
    let total = json_f64(&quota["total"])
        .or_else(|| json_f64(&quota["total_quota"]))
        .or_else(|| json_f64(&quota["limit"]));
    let used = json_f64(&quota["used"])
        .or_else(|| json_f64(&quota["used_quota"]))
        .or_else(|| total.map(|t| (t - remaining).max(0.0)))
        .unwrap_or(0.0)
        .max(0.0);
    let total_granted = total.unwrap_or(remaining + used).max(remaining);

    let refresh_at_ms = if plan["is_subscribed"].as_bool() == Some(true) {
        parse_time_ms(&plan["next_refresh_date"])
    } else {
        0
    };

    let mut groups = Vec::new();
    let mut items = Vec::new();
    let mut expiring_amount = 0.0_f64;

    if let Some(w_root) = wallets {
        let w = context_data(w_root);
        let soon = &w["expiring_soon"];
        expiring_amount = json_f64(&soon["total_balance"]).unwrap_or(0.0).max(0.0);
        let mut earliest_expiry = i64::MAX;
        if let Some(arr) = w["active_wallets"]["wallets"]
            .as_array()
            .or_else(|| soon["wallets"].as_array())
        {
            for wallet in arr {
                let bal = json_f64(&wallet["balance"]).unwrap_or(0.0).max(0.0);
                if bal <= 0.0 {
                    continue;
                }
                let exp = parse_time_ms(&wallet["valid_to"]);
                if exp > now_ms {
                    earliest_expiry = earliest_expiry.min(exp);
                }
                items.push(CreditItem {
                    credit_type: CREDIT_KIND_BENEFIT.to_string(),
                    granted: bal,
                    consumed: 0.0,
                    remaining: bal,
                    granted_at_ms: 0,
                    expire_at_ms: if exp > now_ms { exp } else { 0 },
                    package_name: wallet["name"]
                        .as_str()
                        .unwrap_or("积分钱包")
                        .to_string(),
                    refresh_at_ms: 0,
                });
            }
        }
        let (monthly_time, monthly_uses_expiry) = if refresh_at_ms > 0 {
            (refresh_at_ms, false)
        } else if earliest_expiry != i64::MAX {
            (earliest_expiry, true)
        } else {
            (0, false)
        };
        let buckets = [
            ("daily_credits", CREDIT_KIND_BENEFIT, "每日积分", 0_i64, false),
            (
                "monthly_credits",
                CREDIT_KIND_PLAN_BASE,
                "每月积分",
                monthly_time,
                monthly_uses_expiry,
            ),
            ("longterm_credits", CREDIT_KIND_PLAN_BONUS, "长期积分", 0_i64, false),
        ];
        for (field, kind, label, time_ms, uses_expiry) in buckets {
            let amt = json_f64(&w[field]["total_balance"]).unwrap_or(0.0).max(0.0);
            if amt > 0.0 {
                groups.push(CreditGroup {
                    kind: kind.to_string(),
                    name: label.to_string(),
                    total: amt,
                    used: 0.0,
                    remaining: amt,
                    count: 1,
                    time_ms,
                    uses_expiry,
                });
            }
        }
    }

    items.sort_by_key(|i| {
        if i.expire_at_ms > 0 {
            i.expire_at_ms
        } else {
            i64::MAX
        }
    });
    groups.sort_by_key(|g| CreditGroup::kind_order(&g.kind));

    let plan_name = plan["name"].as_str().unwrap_or("").trim();
    let message = if !plan_name.is_empty() {
        format!("套餐：{plan_name}")
    } else {
        String::new()
    };

    Quota {
        total_granted,
        total_consumed: used,
        total_remaining: remaining,
        items,
        message,
        expiring_amount,
        refresh_at_ms,
        credit_groups: groups,
    }
}

fn parse_team_quota(ctx: &Value, usage: &Value) -> Option<Quota> {
    let data = context_data(usage);
    let member = data
        .get("user_quota")
        .filter(|v| v.is_object())
        .or_else(|| data.get("userQuota").filter(|v| v.is_object()));
    let org_rem = json_f64(&data["org"]["remaining"]).unwrap_or(0.0).max(0.0);

    let mut groups = Vec::new();
    let mut total_remaining = 0.0;
    let mut total_granted = 0.0;
    let mut total_consumed = 0.0;

    if let Some(m) = member {
        let rem = json_f64(&m["remaining"]).unwrap_or(0.0).max(0.0);
        let tot = json_f64(&m["total"]).unwrap_or(rem).max(rem);
        let used = json_f64(&m["used"])
            .unwrap_or((tot - rem).max(0.0))
            .max(0.0);
        total_remaining += rem;
        total_granted += tot;
        total_consumed += used;
        groups.push(CreditGroup {
            kind: CREDIT_KIND_PLAN_BASE.to_string(),
            name: "成员积分".to_string(),
            total: tot,
            used,
            remaining: rem,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
    }
    if org_rem > 0.0 {
        total_remaining += org_rem;
        total_granted += org_rem;
        groups.push(CreditGroup {
            kind: CREDIT_KIND_ADDON.to_string(),
            name: "企业积分".to_string(),
            total: org_rem,
            used: 0.0,
            remaining: org_rem,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
    }
    if groups.is_empty() {
        return None;
    }

    let plan_name = context_data(ctx)["plan"]["name"].as_str().unwrap_or("").trim();
    Some(Quota {
        total_granted,
        total_consumed,
        total_remaining,
        items: Vec::new(),
        message: if !plan_name.is_empty() {
            format!("团队套餐：{plan_name}")
        } else {
            String::new()
        },
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups: groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析auth_v2明文json与官方网关校验() {
        let raw = r#"{
            "token": "qw_tok_123",
            "expiresAt": "2026-12-30T00:00:00Z",
            "endpoints": {"apiOrigin": "https://gateway.qwenwork.cn"},
            "user": {"id": "qw_u1", "name": "千问测试"}
        }"#;
        let s = parse_signin_json(raw).expect("应解析成功");
        assert_eq!(s.token, "qw_tok_123");
        assert_eq!(s.user_id, "qw_u1");
        assert_eq!(s.label, "千问测试");
        assert_eq!(s.api_origin, DEFAULT_BASE_URL);
        assert!(!s.enterprise_iam);
        assert_eq!(sanitize_origin("https://evil.example.com"), DEFAULT_BASE_URL);
    }

    #[test]
    fn 解析个人账号额度与钱包分桶() {
        let ctx = json!({
            "code": "ok",
            "data": {
                "user": {"id": "u1", "name": "测试用户", "is_biz": false},
                "plan": {"name": "个人免费版", "is_personal_version": true, "is_subscribed": false},
                "quota": {"total": null, "used": null, "remaining": 380.5}
            }
        });
        let wallets = json!({
            "code": "ok",
            "data": {
                "monthly_credits": {"total_balance": 100},
                "longterm_credits": {"total_balance": 280.5},
                "expiring_soon": {
                    "total_balance": 100,
                    "wallets": [{"balance": 100, "valid_to": "2026-12-31T23:59:59Z"}]
                }
            }
        });
        let now_ms = chrono::DateTime::parse_from_rfc3339("2026-12-22T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        let q = parse_personal_quota(&ctx, Some(&wallets), now_ms);
        assert_eq!(q.total_remaining, 380.5);
        assert_eq!(q.expiring_amount, 100.0);
        assert_eq!(q.credit_groups.len(), 2);
        assert_eq!(q.items.len(), 1);
        assert!(q.items[0].expire_at_ms > now_ms);
        assert_eq!(q.message, "套餐：个人免费版");
    }

    #[test]
    fn 解析团队账号额度() {
        let ctx = json!({
            "code": "ok",
            "data": {
                "user": {"is_biz": true},
                "plan": {"name": "企业版", "is_personal_version": false}
            }
        });
        let usage = json!({
            "code": "ok",
            "data": {
                "user_quota": {"total": 500, "used": 120, "remaining": 380},
                "org": {"remaining": 2000}
            }
        });
        assert!(is_team_context(&ctx));
        let q = parse_team_quota(&ctx, &usage).expect("应解析出团队额度");
        assert_eq!(q.total_remaining, 2380.0);
        assert_eq!(q.total_consumed, 120.0);
        assert_eq!(q.credit_groups.len(), 2);
    }

    #[tokio::test]
    #[ignore = "依赖本机千问办公登录态与真实网络，只读探测"]
    async fn 本机千问办公只读探测() {
        let p = QwenWorkProvider::new();
        let local = QwenWorkProvider::read_local_signin();
        println!(
            "LOCAL_SIGNIN found={} api_origin={:?} enterprise_iam={:?}",
            local.is_some(),
            local.as_ref().map(|s| &s.api_origin),
            local.as_ref().map(|s| s.enterprise_iam),
        );
        let found = p.discover().await.expect("discover failed");
        println!("DISCOVER count={}", found.len());
        for (acc, cred) in &found {
            println!("  account id={} label={} origin={}", acc.id, acc.label, acc.origin);
            let (token, origin) = QwenWorkProvider::current_auth(acc, cred).expect("auth");
            let ctx = p.get_json(&origin, CONTEXT_PATH, &token, "context").await;
            if let Ok(v) = &ctx {
                let s = v.to_string();
                println!("  RAW context(trunc)={}", &s[..s.len().min(1000)]);
            } else {
                println!("  RAW context err={:?}", ctx);
            }
            let wallets = p.get_json(&origin, WALLETS_PATH, &token, "wallets").await;
            if let Ok(v) = &wallets {
                let s = v.to_string();
                println!("  RAW wallets(trunc)={}", &s[..s.len().min(1000)]);
            } else {
                println!("  RAW wallets err={:?}", wallets);
            }
            let st = p.status(acc, cred).await;
            println!("  STATUS={:?}", st);
            let q = p.quota(acc, cred).await;
            println!("  QUOTA={:?}", q);
        }
    }
}
