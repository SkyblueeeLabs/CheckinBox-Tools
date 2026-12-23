//! 各平台客户端「真实内置可用模型」实时读取。
//!
//! 原则：只展示客户端实时接口或本机客户端同步配置里**真实存在且可直接选用**的内置模型，
//! 不手写静态猜测清单，也不混入用户自配的 BYOK 外部 API 模型。

use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::providers::loomy::LoomyProvider;
use crate::providers::workbuddy;

/// 单条真实可用模型。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientModel {
    pub id: String,
    pub name: String,
    /// 可选徽标（如 "免费" / "x0.15" / "x2.0"）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tag: String,
    pub free: bool,
    /// 可选上下文窗口简写（如 "1M" / "512K"）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
}

/// 某平台的实时模型目录结果。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformModelsResult {
    pub provider_id: String,
    /// 数据来源简述，如 "客户端实时接口" / "客户端同步配置" / "当前账号套餐"
    pub source: String,
    pub models: Vec<ClientModel>,
}

/// 把 token 上限格式化成简短标签（如 1048576 / 999900 -> "1M", 524288 -> "512K", 202752 -> "200K"）。
fn format_context_window(tokens: u64) -> String {
    if tokens >= 999_500 {
        let m = (tokens as f64 / 1_000_000.0).round().max(1.0) as u64;
        format!("{m}M")
    } else if tokens == 524_288 {
        "512K".to_string()
    } else if tokens == 262_144 {
        "256K".to_string()
    } else if (196_608..=204_800).contains(&tokens) {
        "200K".to_string()
    } else if tokens == 131_072 {
        "128K".to_string()
    } else if tokens >= 1_000 {
        let k = (tokens as f64 / 1_000.0).round() as u64;
        format!("{k}K")
    } else {
        String::new()
    }
}

// ---------------------------------------------------------------------------
// 1. WorkBuddy：实时接口 GET /console/enterprises/{scope}/models
// ---------------------------------------------------------------------------

pub async fn fetch_workbuddy_models(cred: &Value) -> Result<PlatformModelsResult> {
    let payload = workbuddy::fetch_models_payload(cred).await?;
    let models = parse_workbuddy_models_payload(&payload)?;
    Ok(PlatformModelsResult {
        provider_id: "workbuddy".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

/// 按 WorkBuddy 客户端真实可选清单解析 `/models`：
///
/// * 服务端 `models[]` 包含已下线旧模型（GLM-5.0/4.7/4.6、MiniMax-M2.5 等）及文生图/文生视频模型；
/// * 客户端实际对话选择器以 `agents` 中默认 agent（`tags` 含 `"default"` 或 `name == "cli"`）
///   的 `models` 白名单为准，并按 `productFeaturesConfig.ModelRateLimitCap.lines` 去重免费/付费双生 ID
///   （如同时有 `hy4flash-free` 与 `hy4flash` 时只展示 `hy4flash-free`），同时跳过 `auto`。
pub fn parse_workbuddy_models_payload(payload: &Value) -> Result<Vec<ClientModel>> {
    let all_models = payload
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("WorkBuddy 模型目录缺少 models 数组"))?;

    // 1. 提取默认对话 agent 的模型白名单（保持客户端展示顺序）
    let allow_order: Option<Vec<String>> = payload
        .get("agents")
        .and_then(Value::as_array)
        .and_then(|agents| {
            agents
                .iter()
                .find(|a| {
                    a.get("tags")
                        .and_then(Value::as_array)
                        .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some("default")))
                })
                .or_else(|| agents.iter().find(|a| a.get("name").and_then(Value::as_str) == Some("cli")))
                .and_then(|a| a.get("models").and_then(Value::as_array))
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
        })
        .filter(|list| !list.is_empty());

    // 2. 收集免费/付费双生模型的 paidId（如 hy4flash-free 对应 hy4flash），当免费版也在列表里时隐藏付费副本
    let mut suppressed_paid_ids = BTreeSet::new();
    if let Some(lines) = payload
        .pointer("/productFeaturesConfig/ModelRateLimitCap/lines")
        .and_then(Value::as_array)
    {
        for line in lines {
            let free_id = line.get("freeId").and_then(Value::as_str).unwrap_or("");
            let paid_id = line.get("paidId").and_then(Value::as_str).unwrap_or("");
            if !free_id.is_empty() && !paid_id.is_empty() {
                let free_present = match &allow_order {
                    Some(list) => list.iter().any(|id| id == free_id),
                    None => all_models.iter().any(|m| m["id"].as_str() == Some(free_id)),
                };
                if free_present {
                    suppressed_paid_ids.insert(paid_id.to_string());
                }
            }
        }
    }

    let build_entry = |m: &Value| -> Option<ClientModel> {
        let id = m.get("id").and_then(Value::as_str)?.trim();
        if id.is_empty()
            || id.eq_ignore_ascii_case("auto")
            || suppressed_paid_ids.contains(id)
        {
            return None;
        }
        // 跳过媒体生成模型（文生图 / 图生图 / 文生视频），只保留对话模型
        if let Some(tags) = m.get("tags").and_then(Value::as_array) {
            let is_media = tags.iter().filter_map(Value::as_str).any(|t| {
                matches!(
                    t,
                    "text-to-image" | "image-to-image" | "text-to-video" | "image-to-video"
                )
            });
            if is_media {
                return None;
            }
        }
        let name = m
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        let raw_credits = m.get("credits").and_then(Value::as_str).unwrap_or("").trim();
        let clean_credits = raw_credits
            .strip_suffix("credits")
            .or_else(|| raw_credits.strip_suffix("Credits"))
            .unwrap_or(raw_credits)
            .trim()
            .to_string();
        let desc = m
            .get("descriptionZh")
            .and_then(Value::as_str)
            .or_else(|| m.get("description").and_then(Value::as_str))
            .unwrap_or("");
        let has_free_badge = m
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|tags| {
                tags.iter()
                    .filter_map(Value::as_str)
                    .any(|t| t.contains("限时免费") || t.contains("免费"))
            });
        let free = workbuddy::is_free_multiplier(&clean_credits)
            || has_free_badge
            || desc.contains("限免")
            || desc.contains("免费")
            || name.contains("Free");
        let tag = if free {
            if has_free_badge {
                "限时免费".to_string()
            } else {
                "免费".to_string()
            }
        } else {
            clean_credits
        };
        let mut max_ctx = m.get("maxInputTokens").and_then(Value::as_u64).unwrap_or(0);
        if let Some(supported) = m
            .pointer("/contextWindow/supportedLengths")
            .and_then(Value::as_array)
        {
            for len in supported.iter().filter_map(Value::as_u64) {
                max_ctx = max_ctx.max(len);
            }
        }
        let context = format_context_window(max_ctx);
        Some(ClientModel {
            id: id.to_string(),
            name,
            tag,
            free,
            context,
        })
    };

    let mut out = Vec::new();
    if let Some(order) = allow_order {
        for wanted_id in order {
            if let Some(m) = all_models
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(wanted_id.as_str()))
            {
                if let Some(entry) = build_entry(m) {
                    out.push(entry);
                }
            }
        }
    } else {
        for m in all_models {
            if let Some(entry) = build_entry(m) {
                out.push(entry);
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. MiniMax Code：读取本机 ~/.minimax/config.yaml -> provider.minimax.models
// ---------------------------------------------------------------------------

pub fn read_minimax_models() -> Result<PlatformModelsResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("无法定位用户主目录"))?;
    let path = home.join(".minimax").join("config.yaml");
    if !path.is_file() {
        return Err(anyhow!("未找到本机 MiniMax 客户端模型配置（~/.minimax/config.yaml）"));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| anyhow!("读取 MiniMax config.yaml 失败：{e}"))?;
    let models = parse_minimax_config_yaml(&text);
    Ok(PlatformModelsResult {
        provider_id: "minimax".to_string(),
        source: "客户端同步配置".to_string(),
        models,
    })
}

/// 轻量缩进解析 `~/.minimax/config.yaml` 里 `provider.minimax.models` 下的内置模型。
///
/// 只取 `provider -> minimax -> models` 节点，绝不混入用户自定义的其他 provider。
pub fn parse_minimax_config_yaml(yaml: &str) -> Vec<ClientModel> {
    let mut in_provider = false;
    let mut in_minimax = false;
    let mut in_models = false;
    let mut current: Option<ClientModel> = None;
    let mut current_max_ctx: u64 = 0;
    let mut in_limit = false;
    let mut in_ctx_options = false;
    let mut out = Vec::new();

    let flush = |cur: &mut Option<ClientModel>, max_ctx: &mut u64, out: &mut Vec<ClientModel>| {
        if let Some(mut m) = cur.take() {
            if !m.id.is_empty() {
                m.context = format_context_window(*max_ctx);
                out.push(m);
            }
        }
        *max_ctx = 0;
    };

    for raw_line in yaml.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start_matches(' ').len();

        if indent == 0 {
            flush(&mut current, &mut current_max_ctx, &mut out);
            in_provider = trimmed == "provider:";
            in_minimax = false;
            in_models = false;
            in_limit = false;
            in_ctx_options = false;
            continue;
        }
        if !in_provider {
            continue;
        }
        if indent == 2 {
            flush(&mut current, &mut current_max_ctx, &mut out);
            in_minimax = trimmed == "minimax:";
            in_models = false;
            in_limit = false;
            in_ctx_options = false;
            continue;
        }
        if !in_minimax {
            continue;
        }
        if indent == 4 {
            flush(&mut current, &mut current_max_ctx, &mut out);
            in_models = trimmed == "models:";
            in_limit = false;
            in_ctx_options = false;
            continue;
        }
        if !in_models {
            continue;
        }
        if indent == 6 && trimmed.ends_with(':') {
            flush(&mut current, &mut current_max_ctx, &mut out);
            in_limit = false;
            in_ctx_options = false;
            let id = trimmed
                .trim_end_matches(':')
                .trim()
                .trim_matches(['"', '\''])
                .to_string();
            if !id.is_empty() {
                current = Some(ClientModel {
                    name: id.clone(),
                    id,
                    tag: String::new(),
                    free: false,
                    context: String::new(),
                });
            }
            continue;
        }
        if let Some(ref mut model) = current {
            if indent == 8 {
                in_limit = trimmed == "limit:";
                in_ctx_options = trimmed == "contextWindowOptions:";
                if let Some(rest) = trimmed.strip_prefix("name:") {
                    let val = rest.trim().trim_matches(['"', '\'']);
                    if !val.is_empty() {
                        // MiniMax config 里如 MiniMax-M4 对应 name: M4，展示完整官方名更清晰
                        model.name = if model.id.starts_with("MiniMax-") && !val.starts_with("MiniMax") {
                            format!("MiniMax-{val}")
                        } else {
                            val.to_string()
                        };
                    }
                }
            } else if indent == 10 && in_limit {
                if let Some(rest) = trimmed.strip_prefix("context:") {
                    if let Ok(tokens) = rest.trim().parse::<u64>() {
                        current_max_ctx = current_max_ctx.max(tokens);
                    }
                }
            } else if indent >= 10 && in_ctx_options {
                if let Some(rest) = trimmed.strip_prefix('-') {
                    if let Ok(tokens) = rest.trim().parse::<u64>() {
                        current_max_ctx = current_max_ctx.max(tokens);
                    }
                }
            }
        }
    }
    flush(&mut current, &mut current_max_ctx, &mut out);
    out
}

// ---------------------------------------------------------------------------
// 3. 讯飞 Loomy：优先读取 v2 `Cache/official-models/models.json`，回退旧版 `opencode/opencode.json`
// ---------------------------------------------------------------------------

pub fn read_loomy_models() -> Result<PlatformModelsResult> {
    let roots = LoomyProvider::candidate_roots();
    // 1. 优先读取 Loomy 2.x 官方模型缓存（与客户端选择器 1:1 同步）
    for root in &roots {
        for rel in [
            "Cache/official-models/models.json",
            "cache/official-models/models.json",
        ] {
            let path = root.join(rel);
            if path.is_file() {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| anyhow!("读取 Loomy official-models/models.json 失败：{e}"))?;
                let json: Value = serde_json::from_str(&text)
                    .map_err(|e| anyhow!("解析 Loomy official-models/models.json 失败：{e}"))?;
                let models = parse_loomy_official_models_json(&json);
                if !models.is_empty() {
                    return Ok(PlatformModelsResult {
                        provider_id: "loomy".to_string(),
                        source: "客户端同步配置".to_string(),
                        models,
                    });
                }
            }
        }
    }

    // 2. 兼容 Loomy 0.9.x 旧版 opencode/opencode.json
    let mut candidates: Vec<PathBuf> = Vec::new();
    for root in roots {
        candidates.push(root.join("opencode").join("opencode.json"));
        candidates.push(root.join("opencode.json"));
    }
    let Some(path) = candidates.into_iter().find(|p| p.is_file()) else {
        return Err(anyhow!(
            "未找到本机 Loomy 客户端同步的模型配置（official-models/models.json）"
        ));
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| anyhow!("读取 Loomy opencode.json 失败：{e}"))?;
    let json: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("解析 Loomy opencode.json 失败：{e}"))?;
    let models = parse_loomy_opencode_json(&json);
    Ok(PlatformModelsResult {
        provider_id: "loomy".to_string(),
        source: "客户端同步配置".to_string(),
        models,
    })
}

/// 解析 Loomy 2.x `Cache/official-models/models.json` 中的对话文本模型
/// （跳过 `auto` 及纯文生图/文生视频模型）。
pub fn parse_loomy_official_models_json(doc: &Value) -> Vec<ClientModel> {
    let Some(items) = doc.get("value").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if id.is_empty() || id.eq_ignore_ascii_case("auto") {
            continue;
        }
        // 只保留对话文本模型（outputTypes 含 "text"；排除 image / video 生成模型）
        let is_text = item
            .get("outputTypes")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().any(|t| t.as_str() == Some("text")))
            .unwrap_or(true);
        if !is_text {
            continue;
        }
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);

        let mult = item
            .get("display_multiplier")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
        let free = mult.is_some_and(|m| m == 0.0);
        let mut tag_parts: Vec<String> = item
            .get("tags")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.get("label").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if let Some(m) = mult {
            if m == 0.0 {
                tag_parts.push("免费".to_string());
            } else {
                tag_parts.push(format!("{m:.2}x"));
            }
        }
        let tag = tag_parts.join(" ");

        let context = item
            .get("contextWindow")
            .and_then(Value::as_u64)
            .map(format_context_window)
            .unwrap_or_default();

        out.push(ClientModel {
            id: id.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    out
}

/// 解析 Loomy `opencode.json` 中的官方内置 `provider.imodel.models`（排除 `auto` 与用户自定义 provider）。
pub fn parse_loomy_opencode_json(doc: &Value) -> Vec<ClientModel> {
    let Some(models_obj) = doc
        .get("provider")
        .and_then(|p| p.get("imodel"))
        .and_then(|im| im.get("models"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (id, entry) in models_obj {
        if id.eq_ignore_ascii_case("auto") {
            continue;
        }
        let raw_name = entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id.as_str());
        let (clean_name, tag, free) = parse_loomy_model_label(raw_name);
        let context = entry
            .get("limit")
            .and_then(|l| l.get("context"))
            .and_then(Value::as_u64)
            .map(format_context_window)
            .unwrap_or_default();
        out.push(ClientModel {
            id: id.clone(),
            name: if clean_name.is_empty() {
                id.clone()
            } else {
                clean_name
            },
            tag,
            free,
            context,
        });
    }
    out
}

/// 把 Loomy 的标签如 `Spark-X2.6 正式版(限时免费)(x0.0)` / `DeepSeek V4.1 Flash(x2.0)` 拆成干净名称 + 徽标。
fn parse_loomy_model_label(raw: &str) -> (String, String, bool) {
    let normalized = raw.replace('（', "(").replace('）', ")");
    let mut name_parts = Vec::new();
    let mut multiplier = String::new();
    let mut is_free = normalized.contains("限时免费") || normalized.contains("免费");

    let mut rest = normalized.as_str();
    while let Some(open) = rest.find('(') {
        let prefix = rest[..open].trim();
        if !prefix.is_empty() {
            name_parts.push(prefix.to_string());
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        let inside = after_open[..close].trim();
        let lower = inside.to_ascii_lowercase();
        if lower.starts_with('x') && lower[1..].parse::<f64>().is_ok() {
            if lower[1..].parse::<f64>().unwrap_or(1.0) == 0.0 {
                is_free = true;
            } else {
                multiplier = inside.to_string();
            }
        } else if inside.contains("免费") {
            is_free = true;
        } else if !inside.is_empty() {
            name_parts.push(format!("({inside})"));
        }
        rest = &after_open[close + 1..];
    }
    let tail = rest.trim();
    if !tail.is_empty() {
        name_parts.push(tail.to_string());
    }
    let clean_name = name_parts.join(" ").trim().to_string();
    let tag = if is_free {
        "限时免费".to_string()
    } else {
        multiplier
    };
    (clean_name, tag, is_free)
}

// ---------------------------------------------------------------------------
// 4. 商汤小浣熊：优先实时接口 GET /api/web/llm/v2/model_catalog，回退本机 model-profiles.json
// ---------------------------------------------------------------------------

pub async fn fetch_xiaohuanxiong_models(
    account: &crate::core::provider::Account,
    cred: &Value,
) -> Result<PlatformModelsResult> {
    let provider = crate::providers::xiaohuanxiong::XiaohuanxiongProvider::new();
    match provider.fetch_model_catalog(account, cred).await {
        Ok(payload) => {
            let models = parse_xiaohuanxiong_catalog(&payload);
            if !models.is_empty() {
                return Ok(PlatformModelsResult {
                    provider_id: "xiaohuanxiong".to_string(),
                    source: "客户端实时接口".to_string(),
                    models,
                });
            }
        }
        Err(_) => {}
    }
    read_xiaohuanxiong_models()
}

fn format_compact_multiplier(v: f64) -> String {
    let s = format!("{v:.2}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}x")
}

/// 解析商汤小浣熊 `/api/web/llm/v2/model_catalog`：
/// - 仅保留 `visible == true` 的对话模型（自动跳过内部 `raccoon-*` 默认路由与隐藏项）
/// - 提取限免状态（`limited_free`）、限时折扣与实际消耗倍率（`billing_effective_multiplier`）
/// - 提取 `params.context_window` 最大上下文窗口
pub fn parse_xiaohuanxiong_catalog(payload: &Value) -> Vec<ClientModel> {
    let Some(categories) = payload
        .pointer("/data/categories")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let chat_cat = categories
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("chat"))
        .or_else(|| categories.first());
    let Some(models_arr) = chat_cat
        .and_then(|c| c.get("models"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in models_arr {
        if item.get("visible").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let id = item
            .get("name")
            .or_else(|| item.get("model_name"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        if id.is_empty() || name.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }

        let status = item
            .get("billing_status")
            .and_then(Value::as_str)
            .unwrap_or("");
        let eff = item
            .get("billing_effective_multiplier")
            .and_then(Value::as_f64)
            .or_else(|| item.get("billing_multiplier").and_then(Value::as_f64))
            .filter(|n| n.is_finite());
        let orig = item
            .get("billing_multiplier")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());

        let free = status == "limited_free" || eff.is_some_and(|v| v == 0.0);
        let tag = if free {
            "限免中".to_string()
        } else if let Some(e) = eff {
            let mult = format_compact_multiplier(e);
            if status == "discount" || orig.is_some_and(|o| e < o) {
                format!("限时折扣 {mult}")
            } else {
                mult
            }
        } else {
            String::new()
        };

        let context = item
            .pointer("/params/context_window")
            .and_then(Value::as_u64)
            .map(format_context_window)
            .unwrap_or_default();

        out.push(ClientModel {
            id: id.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    out
}

pub fn read_xiaohuanxiong_models() -> Result<PlatformModelsResult> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("无法定位用户主目录"))?;
    let path = home
        .join(".office-raccoon")
        .join("agent")
        .join("config")
        .join("model-profiles.json");
    if !path.is_file() {
        return Err(anyhow!(
            "未找到本机小浣熊客户端模型配置（~/.office-raccoon/agent/config/model-profiles.json）"
        ));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| anyhow!("读取小浣熊 model-profiles.json 失败：{e}"))?;
    let json: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("解析小浣熊 model-profiles.json 失败：{e}"))?;
    let models = parse_xiaohuanxiong_profiles(&json);
    Ok(PlatformModelsResult {
        provider_id: "xiaohuanxiong".to_string(),
        source: "客户端同步配置".to_string(),
        models,
    })
}

pub fn parse_xiaohuanxiong_profiles(doc: &Value) -> Vec<ClientModel> {
    let Some(profiles) = doc.get("profiles").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut ids = BTreeSet::new();
    for profile in profiles.values() {
        let Some(thinking) = profile
            .get("raccoonThinkingModels")
            .and_then(Value::as_object)
        else {
            continue;
        };
        for id in thinking.keys() {
            // 跳过内部匿名占位 ID（如 raccoon-090dd3），只保留真实托管模型 sn-*
            if id.starts_with("sn-") {
                ids.insert(id.clone());
            }
        }
    }
    ids.into_iter()
        .map(|id| ClientModel {
            name: format_xiaohuanxiong_model_name(&id),
            id,
            tag: String::new(),
            free: false,
            context: String::new(),
        })
        .collect()
}

fn format_xiaohuanxiong_model_name(id: &str) -> String {
    let raw = id.strip_prefix("sn-").unwrap_or(id);
    if let Some(rest) = raw.strip_prefix("sensenova-") {
        let parts: Vec<&str> = rest.split('-').collect();
        if parts.len() >= 2
            && parts[0].chars().all(|c| c.is_ascii_digit())
            && parts[1].chars().all(|c| c.is_ascii_digit())
        {
            let tail = parts[2..]
                .iter()
                .map(|s| capitalize_token(s))
                .collect::<Vec<_>>()
                .join(" ");
            return if tail.is_empty() {
                format!("SenseNova {}.{}", parts[0], parts[1])
            } else {
                format!("SenseNova {}.{} {tail}", parts[0], parts[1])
            };
        }
        return format!("SenseNova {rest}");
    }
    if let Some(rest) = raw.strip_prefix("minimax-") {
        return format!("MiniMax-{}", rest.to_ascii_uppercase());
    }
    if let Some(rest) = raw.strip_prefix("glm-") {
        return format!("GLM-{}", join_semver_tokens(rest));
    }
    if let Some(rest) = raw.strip_prefix("kimi-") {
        return format!("Kimi-{}", join_alpha_version_tokens(rest));
    }
    if let Some(rest) = raw.strip_prefix("deepseek-") {
        return format!("DeepSeek-{}", join_alpha_version_tokens(rest));
    }
    raw.to_string()
}

fn capitalize_token(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn join_semver_tokens(rest: &str) -> String {
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() >= 2
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
    {
        let mut out = format!("{}.{}", parts[0], parts[1]);
        for p in &parts[2..] {
            out.push('-');
            out.push_str(&capitalize_token(p));
        }
        return out;
    }
    rest.to_string()
}

fn join_alpha_version_tokens(rest: &str) -> String {
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() >= 2
        && parts[0].len() >= 2
        && parts[0].chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && parts[0][1..].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
    {
        let head = parts[0].to_ascii_uppercase();
        let mut out = format!("{head}.{}", parts[1]);
        for p in &parts[2..] {
            out.push('-');
            out.push_str(&capitalize_token(p));
        }
        return out;
    }
    rest.to_string()
}

// ---------------------------------------------------------------------------
// 5. Trae CN：调用本机 `traecli models` 读取实时内置模型列表
// ---------------------------------------------------------------------------

pub async fn fetch_trae_models() -> Result<PlatformModelsResult> {
    let output = tokio::task::spawn_blocking(run_traecli_models)
        .await
        .map_err(|e| anyhow!("执行 traecli models 失败：{e}"))??;
    let models = parse_traecli_models_json(&output)
        .unwrap_or_else(|| parse_traecli_models_output(&output));
    if models.is_empty() {
        return Err(anyhow!("未从 traecli models 读取到内置模型列表"));
    }
    Ok(PlatformModelsResult {
        provider_id: "trae".to_string(),
        source: "Trae 实时目录".to_string(),
        models,
    })
}

fn run_traecli_models() -> Result<String> {
    let candidates = traecli_candidates();
    let mut last_err = String::new();
    for bin in candidates {
        // 优先带 --json，获取倍率（consumptionRate）与最大上下文（maxContextWindow）
        for args in [&["models", "--json"][..], &["models"][..]] {
            let mut cmd = std::process::Command::new(&bin);
            cmd.args(args);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            match cmd.output() {
                Ok(out) if out.status.success() => {
                    let text = String::from_utf8_lossy(&out.stdout).to_string();
                    if !text.trim().is_empty() {
                        return Ok(text);
                    }
                }
                Ok(out) => {
                    last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                }
                Err(e) => {
                    last_err = e.to_string();
                    break;
                }
            }
        }
    }
    Err(anyhow!(
        "无法调用 traecli models（需已安装 Trae CLI 且已同步登录态）：{last_err}"
    ))
}

fn traecli_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            let bin_dir = local.join("Programs").join("TraeCLI").join("bin");
            for name in ["traex.exe", "traecli.cmd"] {
                let p = bin_dir.join(name);
                if p.is_file() {
                    out.push(p);
                }
            }
        }
        out.push(PathBuf::from("traex.exe"));
        out.push(PathBuf::from("traecli.cmd"));
    }
    out.push(PathBuf::from("traecli"));
    out
}

/// 解析 `traecli models --json`：排除 `Auto` 与用户自定义 BYOK 模型，提取倍率与最大上下文。
pub fn parse_traecli_models_json(raw: &str) -> Option<Vec<ClientModel>> {
    let arr: Vec<Value> = serde_json::from_str(raw.trim()).ok()?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in arr {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if name.is_empty() || name.eq_ignore_ascii_case("auto") {
            continue;
        }
        let trae_meta = item.pointer("/_meta/trae");
        // 排除用户自定义 BYOK 模型
        if trae_meta
            .and_then(|m| m.get("isUserCustomModel"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            continue;
        }
        let id = item
            .get("config_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(name)
            .to_string();
        if !seen.insert(id.clone()) {
            continue;
        }

        let rate = trae_meta
            .and_then(|m| m.get("consumptionRate"))
            .and_then(Value::as_f64);
        let free = rate.is_some_and(|r| r == 0.0);
        let tag = match rate {
            Some(r) if r == 0.0 => "免费".to_string(),
            Some(r) if r > 0.0 => {
                let s = format!("{r:.2}");
                let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                format!("x{trimmed}")
            }
            _ => String::new(),
        };

        let mut max_ctx = item
            .get("context_window")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(m) = trae_meta {
            if let Some(c) = m.get("contextWindow").and_then(Value::as_u64) {
                max_ctx = max_ctx.max(c);
            }
            if let Some(c) = m.get("maxContextWindow").and_then(Value::as_u64) {
                max_ctx = max_ctx.max(c);
            }
        }
        let context = format_context_window(max_ctx);

        out.push(ClientModel {
            id,
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    Some(out)
}

pub fn parse_traecli_models_output(output: &str) -> Vec<ClientModel> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in output.lines() {
        let name = line.trim();
        if name.is_empty()
            || name.eq_ignore_ascii_case("auto")
            || name.contains(' ')
            || name.starts_with("Error:")
        {
            continue;
        }
        if seen.insert(name.to_string()) {
            out.push(ClientModel {
                id: name.to_string(),
                name: name.to_string(),
                tag: String::new(),
                free: false,
                context: String::new(),
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 6. ZCode：从当前账号的实时 quota.credit_groups（model_*）提取可用模型
// ---------------------------------------------------------------------------

pub fn models_from_zcode_quota(quota: &crate::core::provider::Quota) -> PlatformModelsResult {
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    for g in &quota.credit_groups {
        if g.kind.starts_with("model_") && !g.name.trim().is_empty() {
            let name = g.name.trim().to_string();
            if seen.insert(name.clone()) {
                models.push(ClientModel {
                    id: name.clone(),
                    name,
                    tag: String::new(),
                    free: false,
                    context: String::new(),
                });
            }
        }
    }
    PlatformModelsResult {
        provider_id: "zcode".to_string(),
        source: "当前账号套餐".to_string(),
        models,
    }
}

// ---------------------------------------------------------------------------
// 7. 千问办公（QwenWorkCN）：GET {api_origin}/api/desktop/chat-modes
// ---------------------------------------------------------------------------

pub async fn fetch_qwenwork_models(cred: &Value) -> Result<PlatformModelsResult> {
    let token = cred
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("千问办公账号缺少访问令牌"))?;
    let origin = cred
        .get("api_origin")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| *s == "https://gateway.qwenwork.cn" || *s == "https://gateway.qwenwork.ai")
        .unwrap_or("https://gateway.qwenwork.cn");
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("qoderwork/2.8.0")
        .build()?;
    let resp = http
        .get(format!("{origin}/api/desktop/chat-modes"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("X-QwenWork-Version", "2.8.0")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("千问办公模型目录 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp.json().await?;
    let models = parse_qwenwork_chat_modes(&body);
    Ok(PlatformModelsResult {
        provider_id: "qwenwork".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

pub fn parse_qwenwork_chat_modes(body: &Value) -> Vec<ClientModel> {
    let Some(catalog) = body.get("catalog").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in catalog {
        if item.get("enable").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let is_frontier = item.get("frontier").and_then(Value::as_bool).unwrap_or(true);
        // 跳过通用路由档位（auto / 标准 flash / 高级 pro），只保留具体可选模型
        if key.is_empty()
            || key.eq_ignore_ascii_case("auto")
            || (!is_frontier && matches!(key, "flash" | "pro" | "standard" | "fast"))
        {
            continue;
        }
        let zh_name = item
            .pointer("/i18n/display_name/zh")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let en_name = item
            .pointer("/i18n/display_name/en")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let name = zh_name.or(en_name).unwrap_or(key).to_string();
        let pf = item.get("price_factor").and_then(Value::as_f64);
        let free = pf.is_some_and(|v| v == 0.0);
        let tag = match pf {
            Some(v) if v == 0.0 => "免费".to_string(),
            Some(v) => {
                let s = format!("{v:.2}");
                let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                format!("x{trimmed}")
            }
            None => String::new(),
        };
        let mut max_ctx = item
            .get("max_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(cfg) = item.get("context_config").and_then(Value::as_object) {
            for v in cfg.values() {
                if let Some(tc) = v.get("token_count").and_then(Value::as_u64) {
                    max_ctx = max_ctx.max(tc);
                }
            }
        }
        let context = format_context_window(max_ctx);
        out.push(ClientModel {
            id: key.to_string(),
            name,
            tag,
            free,
            context,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// 8. 豆包（Doubao / 豆包工作）：GET https://www.doubao.com/chat/（SSR _ROUTER_DATA）
// ---------------------------------------------------------------------------

pub async fn fetch_doubao_models(cred: &Value) -> Result<PlatformModelsResult> {
    let cookie = crate::providers::doubao::cookie_header_from_cred(cred)?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36 SamanthaDoubao/2.33.3")
        .build()?;
    let resp = http
        .get("https://www.doubao.com/chat/")
        .header("Cookie", cookie)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("豆包页面 HTTP {}", resp.status().as_u16()));
    }
    let html = resp.text().await?;
    let models = parse_doubao_chat_html(&html)?;
    Ok(PlatformModelsResult {
        provider_id: "doubao".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

/// 从豆包 `/chat/` SSR 页面中提取 `window._ROUTER_DATA` 并解析「工作模式」真实可选模型。
pub fn parse_doubao_chat_html(html: &str) -> Result<Vec<ClientModel>> {
    let marker = "window._ROUTER_DATA";
    let pos = html
        .find(marker)
        .ok_or_else(|| anyhow!("豆包页面未返回模型目录（可能需要重新登录）"))?;
    let rest = &html[pos + marker.len()..];
    let brace_offset = rest
        .find('{')
        .ok_or_else(|| anyhow!("豆包 _ROUTER_DATA 缺少 JSON 起始符"))?;
    let json_slice = &rest[brace_offset..];
    let script_end = json_slice
        .find("</script>")
        .unwrap_or(json_slice.len());
    let raw = json_slice[..script_end].trim().trim_end_matches(';').trim();
    let doc: Value =
        serde_json::from_str(raw).map_err(|e| anyhow!("豆包 _ROUTER_DATA 解析失败：{e}"))?;
    parse_doubao_router_data(&doc)
}

pub fn parse_doubao_router_data(doc: &Value) -> Result<Vec<ClientModel>> {
    let entries = doc
        .pointer("/loaderData/chat_layout/chat_layout/actionBarBriefList/rawResponse/data/entry_list")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("豆包模型目录结构变更（缺少 entry_list）"))?;
    let items = entries
        .iter()
        .find(|e| e.get("action_bar_key").and_then(Value::as_str) == Some("coco_deep_thinking"))
        .and_then(|e| e.pointer("/active_switch_conf/menu_conf/item_list"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("豆包模型目录缺少 coco_deep_thinking.item_list"))?;

    let has_office_mode = items.iter().any(|item| {
        item.get("conversation_mode_list")
            .and_then(Value::as_array)
            .is_some_and(|modes| modes.iter().any(|m| m.as_str() == Some("office")))
    });

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            continue;
        }
        if has_office_mode {
            let in_office = item
                .get("conversation_mode_list")
                .and_then(Value::as_array)
                .is_some_and(|modes| modes.iter().any(|m| m.as_str() == Some("office")));
            if !in_office {
                continue;
            }
        } else if matches!(name, "快速" | "专家" | "自动" | "Auto") {
            continue;
        }

        let key = item
            .get("model_item_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        if !seen.insert(format!("{key}|{name}")) {
            continue;
        }

        let raw_tags: Vec<String> = item
            .get("tag_list")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.get("text").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| {
                        // 规范化大小写（如 "0.76X" -> "0.76x"）
                        if let Some(prefix) = s.strip_suffix('X') {
                            if prefix.chars().last().is_some_and(|c| c.is_ascii_digit()) {
                                return format!("{prefix}x");
                            }
                        }
                        s.to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let tag = raw_tags.join(" · ");
        let free = tag.contains("免费") || tag.eq_ignore_ascii_case("0x") || tag.eq_ignore_ascii_case("0.00x");

        // 豆包 SSR 里的 model_extra_params.total_window_size（256000/300000）仅是
        // 工作模式记忆压缩档位（memory_profile: 256k / 300k_230），并非模型最大上下文；
        // 接口未提供真实最大上下文，按约定留空不展示。
        out.push(ClientModel {
            id: key.to_string(),
            name: name.to_string(),
            tag,
            free,
            context: String::new(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 9. 华为码道（CodeArts）：GET /v1/agent-center/agents/detail?agent_id=...
// ---------------------------------------------------------------------------

pub async fn fetch_codearts_models(
    account: &crate::core::provider::Account,
    cred: &Value,
) -> Result<PlatformModelsResult> {
    let payload = crate::providers::codearts::fetch_models_payload(account, cred).await?;
    let models = parse_codearts_agent_detail(&payload)?;
    Ok(PlatformModelsResult {
        provider_id: "codearts".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

fn codearts_credit_ratio_raw(credit: Option<&Value>) -> Option<String> {
    let v = credit?;
    let target = match v {
        Value::Array(arr) => arr.first()?.get("ratio_display")?,
        Value::Object(map) => map.get("ratio_display")?,
        other => other,
    };
    if let Some(n) = target.as_f64().filter(|n| n.is_finite()) {
        return Some(format!("{n:.2}x"));
    }
    target
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let trimmed = s.trim_end_matches(['x', 'X']);
            if let Ok(n) = trimmed.parse::<f64>() {
                if n.is_finite() {
                    return format!("{n:.2}x");
                }
            }
            s.to_string()
        })
}

/// 按 CodeArts 客户端 `ModelService.fetchAgentModels` + `flattenBuiltinModels` 口径解析：
/// - 跳过 `model_type == "third"`（云端第三方）与 `model_type == "custom"`（用户 BYOK）
/// - 跳过 `display_enabled == false`、快速路由档位（`fastmode` / `智速模式`）及客户端历史过滤项
/// - 提取 `credit.ratio_display` 作为消耗倍率（如 `0.08x` / `0.79x` / `1.63x`）与最大上下文窗口
pub fn parse_codearts_agent_detail(payload: &Value) -> Result<Vec<ClientModel>> {
    let raw_models = payload
        .pointer("/gpts/models")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("华为码道模型目录缺少 gpts.models"))?;

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in raw_models {
        let model_type = item
            .get("model_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if model_type == "third" || model_type == "custom" {
            continue;
        }
        let model_mode = item
            .get("model_mode")
            .and_then(Value::as_str)
            .unwrap_or("");
        if model_mode.eq_ignore_ascii_case("fastmode") {
            continue;
        }
        let params = item.get("model_parameters").unwrap_or(&Value::Null);
        if params
            .get("display_enabled")
            .and_then(Value::as_bool)
            == Some(false)
            || item
                .get("display_enabled")
                .and_then(Value::as_bool)
                == Some(false)
        {
            continue;
        }
        let name = item
            .get("model_name")
            .and_then(Value::as_str)
            .or_else(|| params.get("model_name").and_then(Value::as_str))
            .or_else(|| params.get("name").and_then(Value::as_str))
            .unwrap_or("")
            .trim();
        if name.is_empty()
            || matches!(
                name,
                "GLM-5.1" | "Qwen3-VL-235B" | "maas-glm-4.7" | "智速模式" | "Auto"
            )
        {
            continue;
        }
        let id = params
            .get("model_id")
            .and_then(Value::as_str)
            .or_else(|| item.get("model_id").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        if id.eq_ignore_ascii_case("speed") || !seen.insert(id.to_string()) {
            continue;
        }

        let ratio_str = codearts_credit_ratio_raw(item.get("credit"))
            .or_else(|| codearts_credit_ratio_raw(params.get("credit")));
        let is_free_benefit = item
            .get("is_free_benefit")
            .and_then(Value::as_bool)
            .or_else(|| params.get("is_free_benefit").and_then(Value::as_bool))
            .unwrap_or(false);
        let is_zero_ratio = ratio_str.as_deref().is_some_and(|s| {
            s.trim_end_matches(['x', 'X'])
                .parse::<f64>()
                .is_ok_and(|n| n == 0.0)
        });
        let free = is_free_benefit || is_zero_ratio;
        let tag = if is_zero_ratio {
            "免费".to_string()
        } else if let Some(r) = ratio_str {
            r
        } else if is_free_benefit {
            "免费".to_string()
        } else {
            String::new()
        };

        let ctx_tokens = [
            params.get("max_context_window").and_then(Value::as_u64),
            params.get("context_window").and_then(Value::as_u64),
            params.get("input_context_window").and_then(Value::as_u64),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
        let context = format_context_window(ctx_tokens);

        out.push(ClientModel {
            id: id.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 10. WPS 灵犀（Lingxi）：GET /api/aioffice/v1/sessions/plans
// ---------------------------------------------------------------------------

pub async fn fetch_lingxi_models(
    account: &crate::core::provider::Account,
    cred: &Value,
) -> Result<PlatformModelsResult> {
    let provider = crate::providers::lingxi::LingxiProvider::new();
    let payload = provider.fetch_plans_payload(account, cred).await?;
    let models = parse_lingxi_plans_payload(&payload)?;
    Ok(PlatformModelsResult {
        provider_id: "lingxi".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

/// 解析 WPS 灵犀 `/api/aioffice/v1/sessions/plans` 中的 `data.models`
/// （不把 `data.plans` 里的通用档位混进来）。
pub fn parse_lingxi_plans_payload(payload: &Value) -> Result<Vec<ClientModel>> {
    let items = payload
        .pointer("/data/models")
        .or_else(|| payload.get("models"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("WPS 灵犀模型目录缺少 data.models"))?;

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let id = item
            .get("key")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        if name.is_empty() || id.eq_ignore_ascii_case("auto") {
            continue;
        }
        let dedup_id = if id.is_empty() { name } else { id };
        if !seen.insert(dedup_id.to_string()) {
            continue;
        }

        let badge = item
            .get("tag")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let mult_str = item.get("multiplier").and_then(|v| {
            if let Some(s) = v.as_str() {
                let t = s.trim().replace('～', "~");
                (!t.is_empty()).then_some(t)
            } else if let Some(n) = v.as_f64().filter(|n| n.is_finite()) {
                Some(format!("{n:.2}x"))
            } else {
                None
            }
        });
        let free = badge.contains("免费")
            || mult_str.as_deref().is_some_and(|s| {
                s.contains("免费")
                    || s.trim_start_matches('~')
                        .trim()
                        .trim_end_matches(['x', 'X'])
                        .parse::<f64>()
                        .is_ok_and(|n| n == 0.0)
            });
        let mut tag_parts = Vec::new();
        if !badge.is_empty() {
            tag_parts.push(badge.to_string());
        }
        if let Some(m) = mult_str {
            if !tag_parts.iter().any(|p| p.contains(&m)) {
                tag_parts.push(m);
            }
        }
        let tag = tag_parts.join(" ");

        let ctx_tokens = [
            item.get("max_context_tokens").and_then(Value::as_u64),
            item.get("max_context_window").and_then(Value::as_u64),
            item.get("max_input_tokens").and_then(Value::as_u64),
            item.get("context_window").and_then(Value::as_u64),
            item.get("contextWindow").and_then(Value::as_u64),
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(0);
        let context = format_context_window(ctx_tokens);

        out.push(ClientModel {
            id: dedup_id.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 11. Qoder CN：GET https://gateway.qoder.com.cn/qsvr/api/v3/model/list?categories=assistant
// ---------------------------------------------------------------------------

pub async fn fetch_qoder_models(cred: &Value) -> Result<PlatformModelsResult> {
    let token = cred
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Qoder CN 账号缺少访问令牌"))?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Qoder")
        .build()?;
    let resp = http
        .get("https://gateway.qoder.com.cn/qsvr/api/v3/model/list?categories=assistant")
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("Qoder CN 模型目录 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp.json().await?;
    let models = parse_qoder_models_payload(&body)?;
    Ok(PlatformModelsResult {
        provider_id: "qoder".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

/// 解析 Qoder CN `/qsvr/api/v3/model/list?categories=assistant` 中的 `assistant` 列表：
/// - 跳过 `auto` / `fast` 路由档位与非系统来源（如 BYOK）
/// - 提取 `price_factor` 倍率与 `max(max_input_tokens, context_config.*.token_count)` 最大上下文
pub fn parse_qoder_models_payload(payload: &Value) -> Result<Vec<ClientModel>> {
    let items = payload
        .get("assistant")
        .or_else(|| payload.get("qcode"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Qoder CN 模型目录缺少 assistant 数组"))?;

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let key = item
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(key);
        if key.is_empty()
            || name.is_empty()
            || matches!(
                key.to_ascii_lowercase().as_str(),
                "auto" | "fast" | "lite" | "performance" | "efficient"
            )
            || matches!(name, "Auto" | "Fast")
        {
            continue;
        }
        // 只保留系统内置模型，排除自定义/第三方 BYOK
        if let Some(src) = item.get("source").and_then(Value::as_str) {
            if !src.is_empty() && src != "system" {
                continue;
            }
        }
        // 排除桌面端禁用的模型（minimal_version.app 为 "9999.9999.9999" 哨兵，仅云端可用）
        if let Some(min_app) = item
            .pointer("/minimal_version/app")
            .and_then(Value::as_str)
            .map(str::trim)
        {
            if min_app.starts_with("999") {
                continue;
            }
        }
        if !seen.insert(key.to_string()) {
            continue;
        }

        let pf = item
            .get("price_factor")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
        let free = pf.is_some_and(|v| v == 0.0);
        let promo_badge = item
            .pointer("/promotion/badge")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let is_tagged_new = item
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|t| t.as_str() == Some("new")));
        let mut tag_parts = Vec::new();
        if let Some(b) = promo_badge {
            tag_parts.push(b.to_string());
        } else if is_tagged_new {
            tag_parts.push("上新".to_string());
        }
        if let Some(v) = pf {
            if v == 0.0 {
                tag_parts.push("免费".to_string());
            } else {
                let s = format!("{v:.2}");
                let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                // 对整数如 1 补成 1.0x，与客户端展示风格一致
                let mult = if trimmed.contains('.') {
                    format!("{trimmed}x")
                } else {
                    format!("{trimmed}.0x")
                };
                tag_parts.push(mult);
            }
        }
        let tag = tag_parts.join(" ");

        let mut max_ctx = item
            .get("max_input_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if let Some(cfg) = item.get("context_config").and_then(Value::as_object) {
            for v in cfg.values() {
                if let Some(tc) = v.get("token_count").and_then(Value::as_u64) {
                    max_ctx = max_ctx.max(tc);
                }
            }
        }
        let context = format_context_window(max_ctx);

        out.push(ClientModel {
            id: key.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 12. 美团妙手（CatPaw）：POST https://ai.catpaw.meituan.com/api/agent/maas/model-types
// ---------------------------------------------------------------------------

pub async fn fetch_miaoshou_models(
    account: &crate::core::provider::Account,
    cred: &Value,
) -> Result<PlatformModelsResult> {
    let (token, uid) = crate::providers::miaoshou::MiaoshouProvider::current_token_and_uid(account, cred)?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("CatPaw")
        .build()?;
    let resp = http
        .post("https://ai.catpaw.meituan.com/api/agent/maas/model-types")
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header("Cookie", format!("X-Passport-Token={token}"))
        .header("gray-set", "new-agent-sdk")
        .header("user-uid", uid)
        .json(&serde_json::json!({
            "tenant": "CatDesk",
            "scene": "CATX_APP",
            "env": "EXTERNAL"
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("妙手模型目录 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp.json().await?;
    let models = parse_miaoshou_model_types(&body)?;
    Ok(PlatformModelsResult {
        provider_id: "miaoshou".to_string(),
        source: "客户端实时接口".to_string(),
        models,
    })
}

/// 解析妙手 `/api/agent/maas/model-types`：
/// - 跳过 `auto` 路由项
/// - 提取 `extendedInfo.marketingCopy`（如「限时免费」「新」）与 `rateMultiplier`（如 `0.59x`）
/// - 从 `parameterDefinitions[id="context"].values` 取数值最大的上下文档位（如 `1M`）
pub fn parse_miaoshou_model_types(payload: &Value) -> Result<Vec<ClientModel>> {
    let items = payload
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("妙手模型目录缺少 data 数组"))?;

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        let id = item
            .get("modelTypeName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let name = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id);
        if id.is_empty()
            || name.is_empty()
            || id.eq_ignore_ascii_case("auto")
            || name.eq_ignore_ascii_case("auto")
            || !seen.insert(id.to_string())
        {
            continue;
        }

        let copy = item
            .pointer("/extendedInfo/marketingCopy")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        let rate_num = item
            .pointer("/extendedInfo/rateMultiplier")
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
            })
            .filter(|n| n.is_finite());
        let free = copy.contains("免费") || rate_num.is_some_and(|r| r == 0.0);

        let mut tag_parts = Vec::new();
        if !copy.is_empty() {
            tag_parts.push(copy.to_string());
        }
        if let Some(r) = rate_num {
            if r == 0.0 {
                if !copy.contains("免费") {
                    tag_parts.push("限时免费".to_string());
                }
            } else {
                tag_parts.push(format!("{r:.2}x"));
            }
        }
        let tag = tag_parts.join(" ");

        // 取 context 参数定义里数值最大的档位（优先沿用官方 displayName 如 "1M"）
        let context = item
            .get("parameterDefinitions")
            .and_then(Value::as_array)
            .and_then(|defs| {
                defs.iter()
                    .find(|d| d.get("id").and_then(Value::as_str) == Some("context"))
            })
            .and_then(|d| d.get("values"))
            .and_then(Value::as_array)
            .and_then(|vals| {
                vals.iter()
                    .filter_map(|v| {
                        let num = v
                            .get("value")
                            .and_then(|x| {
                                x.as_u64()
                                    .or_else(|| x.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                            })?;
                        let label = v
                            .get("displayName")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| format_context_window(num));
                        Some((num, label))
                    })
                    .max_by_key(|(num, _)| *num)
                    .map(|(_, label)| label)
            })
            .unwrap_or_default();

        out.push(ClientModel {
            id: id.to_string(),
            name: name.to_string(),
            tag,
            free,
            context,
        });
    }
    Ok(out)
}

/// 辅助函数：只用于单测验证路径存在逻辑。
#[allow(dead_code)]
fn _path_is_file(p: &Path) -> bool {
    p.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 解析minimax_config_yaml只取内置minimax模型() {
        let yaml = r#"
logLevel: info
provider:
  minimax:
    name: MiniMax
    models:
      MiniMax-M3:
        name: M3
        limit:
          context: 512000
          output: 128000
        contextWindowOptions:
          - 512000
          - 1000000
      MiniMax-M4:
        name: M4
        limit:
          context: 400000
        contextWindowOptions:
          - 400000
          - 1000000
      DeepSeek-Flash:
        name: DeepSeek-Flash-1214
  custom-byok:
    name: Custom
    models:
      ShouldNotAppear:
        name: Fake
"#;
        let models = parse_minimax_config_yaml(yaml);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].name, "MiniMax-M3");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "MiniMax-M4");
        assert_eq!(models[1].context, "1M");
        assert_eq!(models[2].name, "DeepSeek-Flash-1214");
        assert_eq!(models[2].context, "");
    }

    #[test]
    fn 解析loomy_v2_official_models过滤图片视频与auto并提取倍率与标签() {
        let doc = json!({
            "version": 2,
            "value": [
                {
                    "id": "spark-x2.6",
                    "name": "Spark X2.6",
                    "display_multiplier": 1,
                    "tags": [],
                    "outputTypes": ["text"],
                    "contextWindow": 1048576
                },
                {
                    "id": "deepseek-v4.1-flash-1214",
                    "name": "DeepSeek V4.1 Flash 1214",
                    "display_multiplier": 2,
                    "tags": [{ "label": "推荐模型" }],
                    "outputTypes": ["text"],
                    "contextWindow": 1000000
                },
                {
                    "id": "doubao-seedream-5.5",
                    "name": "doubao-seedream-5.5",
                    "display_multiplier": 1,
                    "outputTypes": ["image"]
                },
                {
                    "id": "auto",
                    "name": "自动",
                    "display_multiplier": 1,
                    "outputTypes": ["text"]
                }
            ]
        });
        let models = parse_loomy_official_models_json(&doc);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Spark X2.6");
        assert_eq!(models[0].tag, "1.00x");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "DeepSeek V4.1 Flash 1214");
        assert_eq!(models[1].tag, "推荐模型 2.00x");
        assert_eq!(models[1].context, "1M");
    }

    #[test]
    fn 解析loomy_opencode_json提取限免与倍率并排除auto() {
        let doc = json!({
            "provider": {
                "imodel": {
                    "models": {
                        "spark-x2.6": {
                            "name": "Spark-X2.6 正式版(限时免费)(x0.0)",
                            "limit": { "context": 1048576 }
                        },
                        "DeepSeek-V4.1-Flash": {
                            "name": "DeepSeek V4.1 Flash(x2.0)",
                            "limit": { "context": 1048576 }
                        },
                        "qwen3.8-flash": {
                            "name": "qwen 3.8 flash（x0.8）"
                        },
                        "auto": {
                            "name": "自动 · 均衡"
                        }
                    }
                },
                "user-byok": {
                    "models": { "custom": { "name": "不应出现" } }
                }
            }
        });
        let models = parse_loomy_opencode_json(&doc);
        assert_eq!(models.len(), 3);
        let spark = models.iter().find(|m| m.id == "spark-x2.6").unwrap();
        assert_eq!(spark.name, "Spark-X2.6 正式版");
        assert!(spark.free);
        assert_eq!(spark.tag, "限时免费");
        assert_eq!(spark.context, "1M");

        let ds = models.iter().find(|m| m.id == "DeepSeek-V4.1-Flash").unwrap();
        assert_eq!(ds.name, "DeepSeek V4.1 Flash");
        assert!(!ds.free);
        assert_eq!(ds.tag, "x2.0");

        let qwen = models.iter().find(|m| m.id == "qwen3.8-flash").unwrap();
        assert_eq!(qwen.name, "qwen 3.8 flash");
        assert_eq!(qwen.tag, "x0.8");
    }

    #[test]
    fn 解析小浣熊model_profiles只取sn模型并格式化名称() {
        let doc = json!({
            "profiles": {
                "p1": {
                    "raccoonThinkingModels": {
                        "raccoon-090dd3": {},
                        "sn-sensenova-6-9-flash": {},
                        "sn-minimax-m4": {},
                        "sn-glm-5-4": {},
                        "sn-kimi-k3-1-pro": {},
                        "sn-deepseek-v4-1-flash-1214": {}
                    }
                }
            }
        });
        let models = parse_xiaohuanxiong_profiles(&doc);
        let names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"SenseNova 6.9 Flash"));
        assert!(names.contains(&"MiniMax-M4"));
        assert!(names.contains(&"GLM-5.4"));
        assert!(names.contains(&"Kimi-K3.1-Pro"));
        assert!(names.contains(&"DeepSeek-V4.1-Flash-1214"));
        assert!(!names.iter().any(|n| n.contains("raccoon")));
    }

    #[test]
    fn 解析qwenwork_chat_modes过滤路由档位并提取倍率与上下文() {
        let body = json!({
            "catalog": [
                { "key": "flash", "frontier": false, "enable": true, "price_factor": 0.1, "i18n": { "display_name": { "zh": "标准" } } },
                { "key": "qwen4-max", "frontier": true, "enable": true, "price_factor": 1.6, "max_input_tokens": 1000000, "i18n": { "display_name": { "en": "Qwen4-Max" } } },
                { "key": "kimi-k3.2-flash", "frontier": true, "enable": true, "price_factor": 0.35, "max_input_tokens": 999900, "i18n": { "display_name": { "en": "Kimi-K3.2-Flash" } } },
                { "key": "disabled-model", "frontier": true, "enable": false, "price_factor": 1.0, "i18n": { "display_name": { "en": "Disabled" } } }
            ]
        });
        let models = parse_qwenwork_chat_modes(&body);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Qwen4-Max");
        assert_eq!(models[0].tag, "x1.6");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "Kimi-K3.2-Flash");
        assert_eq!(models[1].tag, "x0.35");
        assert_eq!(models[1].context, "1M");
    }

    #[test]
    fn 解析traecli_models_json提取倍率最大上下文并排除自定义与auto() {
        let raw = r#"[
            {"name":"Auto","config_name":"auto"},
            {"name":"Seed-2.2-Turbo","config_name":"doubao-seed-2.2-turbo","context_window":256000,"_meta":{"trae":{"contextWindow":256000,"maxContextWindow":1000000,"consumptionRate":0.11,"isUserCustomModel":false}}},
            {"name":"Seed-Code","config_name":"Doubao-Seed-Code","context_window":256000,"_meta":{"trae":{"contextWindow":256000,"consumptionRate":0.06,"isUserCustomModel":false}}},
            {"name":"MyBYOK","config_name":"my-byok","_meta":{"trae":{"isUserCustomModel":true}}}
        ]"#;
        let models = parse_traecli_models_json(raw).expect("应解析 JSON");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Seed-2.2-Turbo");
        assert_eq!(models[0].tag, "x0.11");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "Seed-Code");
        assert_eq!(models[1].tag, "x0.06");
        assert_eq!(models[1].context, "256K");
    }

    #[test]
    fn 解析traecli_models输出排除auto() {
        let raw = "Seed-2.2-Turbo\nGLM-5.4\nAuto\n";
        let models = parse_traecli_models_output(raw);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Seed-2.2-Turbo");
        assert_eq!(models[1].name, "GLM-5.4");
    }

    #[test]
    fn 解析workbuddy_payload按默认agent白名单过滤历史与媒体模型() {
        let payload = json!({
            "agents": [
                {
                    "name": "cli",
                    "tags": ["cli", "default"],
                    "models": ["auto", "hy4flash-free", "hy4flash", "deepseek-v4.1-flash", "glm-5.4"]
                }
            ],
            "productFeaturesConfig": {
                "ModelRateLimitCap": {
                    "lines": [
                        { "freeId": "hy4flash-free", "paidId": "hy4flash" }
                    ]
                }
            },
            "models": [
                { "id": "auto", "name": "Auto" },
                { "id": "hy4flash-free", "name": "Hy4 flash", "credits": "x0.00", "tags": ["badge:限时免费:#FF0000"], "maxInputTokens": 960000 },
                { "id": "hy4flash", "name": "Hy4 flash", "credits": "x0.03", "maxInputTokens": 960000 },
                { "id": "deepseek-v4.1-flash", "name": "DeepSeek-V4.1-Flash", "credits": "x0.11 credits", "maxInputTokens": 1000000 },
                { "id": "glm-5.4", "name": "GLM-5.4", "credits": "x0.69", "maxInputTokens": 1000000 },
                { "id": "glm-4.7", "name": "GLM-4.7", "credits": "x0.23 credits" },
                { "id": "hunyuan-image-alpha", "name": "Hunyuan Image Alpha", "tags": ["text-to-image"] }
            ]
        });
        let models = parse_workbuddy_models_payload(&payload).unwrap();
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["hy4flash-free", "deepseek-v4.1-flash", "glm-5.4"]);
        assert!(models[0].free);
        assert_eq!(models[0].tag, "限时免费");
        assert_eq!(models[0].context, "960K");
        assert_eq!(models[1].tag, "x0.11");
        assert_eq!(models[1].context, "1M");
    }

    #[test]
    fn 解析doubao_chat_html提取工作模式模型倍率与上下文并过滤快速专家() {
        let html = r#"<html><head><script nonce="abc">window._ROUTER_DATA = {
            "loaderData": {
                "chat_layout": {
                    "chat_layout": {
                        "actionBarBriefList": {
                            "rawResponse": {
                                "data": {
                                    "entry_list": [
                                        {
                                            "action_bar_key": "coco_deep_thinking",
                                            "active_switch_conf": {
                                                "menu_conf": {
                                                    "item_list": [
                                                        {
                                                            "model_item_key": "0",
                                                            "name": "快速",
                                                            "conversation_mode_list": ["chat", "creation"]
                                                        },
                                                        {
                                                            "model_item_key": "9",
                                                            "name": "豆包 2.1 Auto",
                                                            "conversation_mode_list": ["office", "creation"],
                                                            "model_extra_params": { "total_window_size": "256000" },
                                                            "tag_list": [{ "text": "小额免费" }]
                                                        },
                                                        {
                                                            "model_item_key": "person-minimax-m4-highspeed",
                                                            "name": "MiniMax M4 高速",
                                                            "conversation_mode_list": ["office", "creation"],
                                                            "model_extra_params": { "total_window_size": "300000" },
                                                            "tag_list": [{ "text": "0.76X" }]
                                                        }
                                                    ]
                                                }
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }
                }
            }
        };</script></head></html>"#;
        let models = parse_doubao_chat_html(html).expect("应解析豆包 SSR");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "豆包 2.1 Auto");
        assert!(models[0].free);
        assert_eq!(models[0].tag, "小额免费");
        assert_eq!(models[0].context, "");
        assert_eq!(models[1].name, "MiniMax M4 高速");
        assert!(!models[1].free);
        assert_eq!(models[1].tag, "0.76x");
        assert_eq!(models[1].context, "");
    }

    #[test]
    fn 解析codearts_agent_detail过滤第三方与旧模型并提取倍率() {
        let payload = json!({
            "gpts": {
                "models": [
                    {
                        "model_name": "GLM-5.3-Flash",
                        "model_type": "admin",
                        "credit": [{ "ratio_display": "0.08x" }],
                        "model_parameters": { "model_id": "glm-5.3-flash", "display_enabled": true, "context_window": 1048576 }
                    },
                    {
                        "model_name": "GLM-5.2",
                        "model_type": "admin",
                        "credit": [{ "ratio_display": "0.7x" }],
                        "model_parameters": { "model_id": "GLM-5.2", "display_enabled": true, "context_window": 202752 }
                    },
                    {
                        "model_name": "OpenPangu-2.1-Pro",
                        "model_type": "admin",
                        "credit": [{ "ratio_display": "0.07x" }],
                        "model_parameters": { "model_id": "openpangu-2.1-pro", "display_enabled": true, "context_window": 524288 }
                    },
                    {
                        "model_name": "智速模式",
                        "model_type": "admin",
                        "model_mode": "fastmode",
                        "model_parameters": { "model_id": "speed", "display_enabled": true }
                    },
                    {
                        "model_name": "GLM-5.1",
                        "model_type": "admin",
                        "model_parameters": { "model_id": "glm-5.1" }
                    },
                    {
                        "model_name": "CloudThird",
                        "model_type": "third",
                        "model_parameters": { "model_id": "third-1" }
                    },
                    {
                        "model_name": "HiddenModel",
                        "model_type": "admin",
                        "model_parameters": { "model_id": "hidden-1", "display_enabled": false }
                    }
                ]
            }
        });
        let models = parse_codearts_agent_detail(&payload).expect("应解析华为码道模型");
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].name, "GLM-5.3-Flash");
        assert_eq!(models[0].tag, "0.08x");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "GLM-5.2");
        assert_eq!(models[1].tag, "0.70x");
        assert_eq!(models[1].context, "200K");
        assert_eq!(models[2].name, "OpenPangu-2.1-Pro");
        assert_eq!(models[2].tag, "0.07x");
        assert_eq!(models[2].context, "512K");
    }

    #[test]
    fn 解析lingxi_plans提取内置模型标签与倍率() {
        let payload = json!({
            "data": {
                "plans": [{ "key": "plan_pro", "name": "专业" }],
                "models": [
                    { "key": "deepseek-v4.1-flash", "name": "DeepSeek V4.1 Flash", "tag": "1214", "multiplier": "～0.12x", "max_context_tokens": 1048576 },
                    { "key": "doubao_seed_2_1_pro", "name": "Doubao-Seed-2.1 Pro", "tag": "", "multiplier": "～0.50x", "max_context_tokens": 262144 },
                    { "key": "hy4-flash", "name": "Hy4-Flash", "tag": "NEW", "multiplier": "0.04x", "max_context_tokens": 1048576 }
                ]
            }
        });
        let models = parse_lingxi_plans_payload(&payload).expect("应解析 WPS 灵犀模型");
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].name, "DeepSeek V4.1 Flash");
        assert_eq!(models[0].tag, "1214 ~0.12x");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "Doubao-Seed-2.1 Pro");
        assert_eq!(models[1].tag, "~0.50x");
        assert_eq!(models[1].context, "256K");
        assert_eq!(models[2].name, "Hy4-Flash");
        assert_eq!(models[2].tag, "NEW 0.04x");
        assert_eq!(models[2].context, "1M");
    }

    #[test]
    fn 解析qoder_assistant模型过滤路由档位并取最大上下文与倍率() {
        let payload = json!({
            "assistant": [
                { "key": "auto", "display_name": "Auto", "source": "system", "price_factor": 0.3 },
                { "key": "fast", "display_name": "Fast", "source": "system", "price_factor": 0.6 },
                {
                    "key": "qmodel_latest",
                    "display_name": "Qwen4-Max",
                    "source": "system",
                    "price_factor": 0.4,
                    "max_input_tokens": 1000000,
                    "context_config": { "200K": { "token_count": 200000 }, "1M": { "token_count": 1000000 } }
                },
                {
                    "key": "qmodel_38o",
                    "display_name": "Qwen3.8-Omni-Flash",
                    "source": "system",
                    "minimal_version": { "app": "9999.9999.9999" },
                    "price_factor": 0.1
                },
                {
                    "key": "jmodel",
                    "display_name": "Step-5",
                    "source": "system",
                    "price_factor": 0.18,
                    "max_input_tokens": 180000,
                    "context_config": { "1M": { "token_count": 1000000 } }
                },
                {
                    "key": "dfmodel",
                    "display_name": "DeepSeek-Flash",
                    "source": "system",
                    "tags": ["new"],
                    "price_factor": 0.1,
                    "context_config": { "1M": { "token_count": 1000000 } }
                },
                {
                    "key": "kmodel_latest",
                    "display_name": "Kimi-K3.1-Pro",
                    "source": "system",
                    "price_factor": 1.0,
                    "context_config": { "1M": { "token_count": 1000000 } }
                }
            ]
        });
        let models = parse_qoder_models_payload(&payload).expect("应解析 Qoder CN 模型");
        assert_eq!(models.len(), 4);
        assert_eq!(models[0].name, "Qwen4-Max");
        assert_eq!(models[0].tag, "0.4x");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "Step-5");
        assert_eq!(models[1].tag, "0.18x");
        assert_eq!(models[1].context, "1M");
        assert_eq!(models[2].name, "DeepSeek-Flash");
        assert_eq!(models[2].tag, "上新 0.1x");
        assert_eq!(models[2].context, "1M");
        assert_eq!(models[3].name, "Kimi-K3.1-Pro");
        assert_eq!(models[3].tag, "1.0x");
        assert_eq!(models[3].context, "1M");
    }

    #[test]
    fn 解析小浣熊model_catalog提取限免折扣倍率与最大上下文() {
        let payload = json!({
            "code": 0,
            "data": {
                "categories": [
                    {
                        "type": "chat",
                        "models": [
                            { "name": "raccoon-090dd3", "description": "Raccoon-Work", "visible": false, "billing_effective_multiplier": 1 },
                            {
                                "name": "sn-sensenova-6-9-flash",
                                "description": "SenseNova-6.9-Flash",
                                "visible": true,
                                "billing_status": "limited_free",
                                "billing_multiplier": 0.5,
                                "billing_effective_multiplier": 0,
                                "params": { "context_window": 1000000 }
                            },
                            {
                                "name": "sn-minimax-m4",
                                "description": "MiniMax-M4",
                                "visible": true,
                                "billing_status": "discount",
                                "billing_multiplier": 1,
                                "billing_effective_multiplier": 0.75,
                                "params": { "context_window": 1000000 }
                            },
                            {
                                "name": "sn-glm-5-3-flash",
                                "description": "GLM-5.3-Flash",
                                "visible": true,
                                "billing_status": "normal",
                                "billing_multiplier": 0.2,
                                "billing_effective_multiplier": 0.2,
                                "params": { "context_window": 1000000 }
                            }
                        ]
                    }
                ]
            }
        });
        let models = parse_xiaohuanxiong_catalog(&payload);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].name, "SenseNova-6.9-Flash");
        assert!(models[0].free);
        assert_eq!(models[0].tag, "限免中");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "MiniMax-M4");
        assert_eq!(models[1].tag, "限时折扣 0.75x");
        assert_eq!(models[2].name, "GLM-5.3-Flash");
        assert_eq!(models[2].tag, "0.2x");
    }

    #[test]
    fn 解析妙手model_types过滤auto并提取限免倍率与最大上下文() {
        let payload = json!({
            "code": 0,
            "data": [
                {
                    "modelTypeName": "LongCat-2.5",
                    "description": "LongCat-2.5",
                    "extendedInfo": { "marketingCopy": "限时免费", "rateMultiplier": "0.00" },
                    "parameterDefinitions": [{ "id": "context", "values": [{ "value": "204800", "displayName": "200K" }, { "value": "800000", "displayName": "1M" }] }]
                },
                {
                    "modelTypeName": "MiniMax-M4",
                    "description": "MiniMax-M4",
                    "extendedInfo": { "marketingCopy": "新", "rateMultiplier": "0.19" },
                    "parameterDefinitions": [{ "id": "context", "values": [{ "value": "800000", "displayName": "1M" }] }]
                },
                { "modelTypeName": "auto", "description": "Auto" }
            ]
        });
        let models = parse_miaoshou_model_types(&payload).expect("应解析妙手模型");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "LongCat-2.5");
        assert!(models[0].free);
        assert_eq!(models[0].tag, "限时免费");
        assert_eq!(models[0].context, "1M");
        assert_eq!(models[1].name, "MiniMax-M4");
        assert!(!models[1].free);
        assert_eq!(models[1].tag, "新 0.19x");
        assert_eq!(models[1].context, "1M");
    }

    #[tokio::test]
    #[ignore = "本机只读探测各平台真实内置模型"]
    async fn live_probe_all_local_models() {
        println!("minimax => {:?}", read_minimax_models().map(|r| r.models.len()));
        if let Ok(loomy) = read_loomy_models() {
            println!("LOOMY parsed count={}:", loomy.models.len());
            for m in &loomy.models {
                println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
            }
        }
        println!("trae => {:?}", fetch_trae_models().await.map(|r| r.models.len()));

        use crate::core::provider::Provider;
        // 探测美团妙手实时内置模型
        let miaoshou = crate::providers::miaoshou::MiaoshouProvider::new();
        if let Ok(found) = miaoshou.discover().await {
            if let Some((acc, cred)) = found.first() {
                match fetch_miaoshou_models(acc, cred).await {
                    Ok(res) => {
                        println!("MIAOSHOU parsed count={}:", res.models.len());
                        for m in &res.models {
                            println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                        }
                    }
                    Err(e) => println!("MIAOSHOU err={e}"),
                }
            }
        }

        // 探测商汤小浣熊实时内置模型
        let xhx = crate::providers::xiaohuanxiong::XiaohuanxiongProvider::new();
        if let Ok(found) = xhx.discover().await {
            if let Some((acc, cred)) = found.first() {
                match fetch_xiaohuanxiong_models(acc, cred).await {
                    Ok(res) => {
                        println!("XIAOHUANXIONG parsed count={}:", res.models.len());
                        for m in &res.models {
                            println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                        }
                    }
                    Err(e) => println!("XIAOHUANXIONG err={e}"),
                }
            }
        }

        // 探测 Qoder CN 模型接口
        let qoder = crate::providers::qoder::QoderProvider::new();
        if let Ok(found) = qoder.discover().await {
            if let Some((_, cred)) = found.first() {
                if let Some(token) = cred["access_token"].as_str() {
                    let http = reqwest::Client::builder()
                        .timeout(std::time::Duration::from_secs(15))
                        .user_agent("Qoder")
                        .build()
                        .unwrap();
                    if let Ok(r) = http
                        .get("https://gateway.qoder.com.cn/qsvr/api/v3/model/list?categories=assistant")
                        .bearer_auth(token)
                        .header("Accept", "application/json")
                        .send()
                        .await
                    {
                        if let Ok(raw) = r.json::<Value>().await {
                            if let Some(arr) = raw.get("assistant").and_then(Value::as_array) {
                                for item in arr {
                                    let k = item["key"].as_str().unwrap_or("");
                                    if matches!(k, "qmodel_38o" | "qmodel_latest" | "dfmodel" | "xmodel") {
                                        println!("QODER raw {} => {}", k, item);
                                    }
                                }
                            }
                            if let Ok(parsed) = parse_qoder_models_payload(&raw) {
                                println!("QODER parsed count={}:", parsed.len());
                                for m in &parsed {
                                    println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 探测 WPS 灵犀实时内置模型与原始字段
        let lingxi = crate::providers::lingxi::LingxiProvider::new();
        if let Ok(found) = lingxi.discover().await {
            if let Some((acc, cred)) = found.first() {
                match lingxi.fetch_plans_payload(acc, cred).await {
                    Ok(raw) => {
                        if let Some(arr) = raw.pointer("/data/models").and_then(Value::as_array) {
                            println!("LINGXI raw data.models count={}:", arr.len());
                            for item in arr {
                                println!("  raw={}", item);
                            }
                        } else {
                            println!("LINGXI raw={}", raw);
                        }
                        if let Ok(parsed) = parse_lingxi_plans_payload(&raw) {
                            println!("LINGXI parsed count={}:", parsed.len());
                            for m in &parsed {
                                println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                            }
                        }
                    }
                    Err(e) => println!("LINGXI err={e}"),
                }
            }
        }

        // 探测华为码道实时内置模型与原始上下文参数
        if let Ok(found) = crate::providers::codearts::CodeartsProvider::new().discover().await {
            if let Some((acc, cred)) = found.first() {
                match crate::providers::codearts::fetch_models_payload(acc, cred).await {
                    Ok(raw) => {
                        if let Some(arr) = raw.pointer("/gpts/models").and_then(Value::as_array) {
                            println!("CODEARTS raw gpts.models count={}:", arr.len());
                            for item in arr {
                                let p = item.get("model_parameters").unwrap_or(&Value::Null);
                                println!(
                                    "  raw name={:?} type={:?} disp={:?} credit={:?} ctx={:?} in_ctx={:?} max_ctx={:?}",
                                    item.get("model_name"),
                                    item.get("model_type"),
                                    p.get("display_enabled"),
                                    item.get("credit"),
                                    p.get("context_window"),
                                    p.get("input_context_window"),
                                    p.get("max_context_window")
                                );
                            }
                        }
                        if let Ok(parsed) = parse_codearts_agent_detail(&raw) {
                            println!("CODEARTS parsed count={}:", parsed.len());
                            for m in &parsed {
                                println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                            }
                        }
                    }
                    Err(e) => println!("CODEARTS err={e}"),
                }
            }
        }

        // 探测豆包实时内置模型
        if let Ok(found) = crate::providers::doubao::DoubaoProvider::new().discover().await {
            if let Some((_, cred)) = found.first() {
                match fetch_doubao_models(cred).await {
                    Ok(res) => {
                        println!("DOUBAO parsed count={}:", res.models.len());
                        for m in &res.models {
                            println!("  id={} name={} tag={} free={} ctx={}", m.id, m.name, m.tag, m.free, m.context);
                        }
                    }
                    Err(e) => println!("DOUBAO err={e}"),
                }
            }
        }

        // 探测 QwenWorkCN 解析后的完整模型列表
        if let Ok(found) = crate::providers::qwenwork::QwenWorkProvider::new().discover().await {
            if let Some((_, cred)) = found.first() {
                match fetch_qwenwork_models(cred).await {
                    Ok(res) => {
                        println!("QWENWORK parsed count={}:", res.models.len());
                        for m in &res.models {
                            println!("  id={} name={} tag={} ctx={}", m.id, m.name, m.tag, m.context);
                        }
                    }
                    Err(e) => println!("QWENWORK err={e}"),
                }
            }
        }
    }
}
