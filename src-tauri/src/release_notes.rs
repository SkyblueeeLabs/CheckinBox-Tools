//! 版本更新说明。
//!
//! 每个版本发布时在 `NOTES` 里补一条，App 首次启动会写进「应用内提醒」
//! （首页右上角铃铛），配置里的标记保证同一版本只发一次。

use tauri::{AppHandle, Manager};

use crate::commands::AppState;
use crate::notifications::{self, NoticeKind};

/// (版本号, 说明正文)。正文按行分段展示。
const NOTES: &[(&str, &str)] = &[
    (
        "0.2.8",
        "修复：换号后无法在 WorkBuddy 项目分组里新建会话——换号迁移漏了分组表的账号归属，\n\
         现在换号时分组与会话一起归入目标账号；部分活跃会话从未跟随迁移的问题也一并修复。\n\
         注意：升级后需要再执行一次切换（切到任意账号 → 切回想用的账号），分组归属即自动修正。\n\
         每次切换前工具仍会自动备份数据库，可回滚。",
    ),
    (
        "0.2.7",
        "新增：Trae CN 换号可以保留聊天记录（默认开启）——切号时把当前账号名下的本地会话挂到目标账号，切回来再挂回去，不复制、不重复。\n\
         新增：换电脑迁移账号（设置 → 账号迁移）——账号池可导出为口令加密的迁移包，也能导出 cockpit-tools 兼容格式；导入先预览、自动留快照，Trae 因令牌绑设备需重新授权。\n\
         修复：Trae 切号后显示未登录（授权绑错设备号）、切过去像新用户看不到会话（uid 融合）、同一账号出现两条并提示「不在账号池」。\n\
         修复：导出迁移包时部分平台的 uid 丢失，导入后会变成重复账号。\n\
         安全：账号池写入加三道保护（临时实例永不落盘、覆盖前留 .bak、迁移与导入前留快照），并自动修正「当前账号」指向已删账号的问题。\n\
         调整：设置 →「说明」默认展开并占满整行，写清「这是什么 / 不是什么」与风险；换号区给不需要同步会话的平台补了原因说明。\n\
         注意：用「本机导入」的 Trae 账号切号会被拦下，需要点「添加账号」授权一次（这是保护，避免客户端登录不完整）。",
    ),
    (
        "0.2.6",
        "新增：CodeArts（华为码道）支持浏览器授权多账号——每个账号独立凭据、独立续期，客户端切到别的号也不影响其他账号签到；支持一键切换客户端账号（自动备份并写回登录态）。\n\
         修复：豆包领取积分后剩余显示为 0（额度接口的千分位数字解析失败）。\n\
         修复：码道切号后客户端与工具共用 refresh_token 的续期冲突。\n\
         调整：官网镜像站与 README 明确区分官网、国内镜像站、Gitee 下载三个入口。\n\
         注意：v0.2.4 及更早版本仍需手动下载一次新版；v0.2.5 起可自动更新。",
    ),
    (
        "0.2.5",
        "修复：新版本检测有时不触发——现在每次启动 1 分钟后必查一次，挂机期间按间隔（默认 6 小时）复查。\n\
         新增：更新源可选（自动 / Gitee 国内镜像 / GitHub），国内无代理也能收到更新；侧栏左下角新增「检查更新」快捷按钮。\n\
         调整：首页公告多源并支持换行完整显示；便携版下载与发布页改指 Gitee 镜像。\n\
         注意：v0.2.4 及更早版本需要手动下载一次 v0.2.5，之后的新版本才能自动更新。",
    ),
    (
        "0.2.4",
        "新增：接入 CodeArts（华为码道）——每日 50 积分自动领取、积分余额（含即将到期）；登录态 2 小时过期后由工具自动续期，不用一直开着客户端。\n\
         新增：ZCode 支持多账号（各查各的额度）、周末 WEEKEND BUILD 探测与提醒，额度按模型拆开显示。\n\
         调整：默认所有平台同时出现在首页、侧栏和启动页蛋里；Qoder CN 归入自动签到区并排在最后（免费老用户已停发，新注册 / 付费用户仍可领）。\n\
         修复：WorkBuddy 换号同步聊天记录支持 NTFS 目录联接（junction），不再把用户共享的会话目录当成符号链接拒绝。\n\
         优化：ZCode 可领取活动探测跟随 4.0.0 客户端；README 与官网截图更新。",
    ),
    (
        "0.2.3",
        "新增：平台按每日福利分三区（自动签到 / 需手动领取 / 仅查看额度），侧栏拖到别的区或在平台设置里即可手动调整；首页同口径展示。\n\
         调整：豆包改为只展示与提醒——官方活动页要求前端 SDK 生成风控字段，工具不再代签；仍保留导入、签到状态、额度与可领取提醒。\n\
         调整：ZCode 没有可领套餐时显示「暂无可领」，不再常驻「待领取」；其 Tokens 活动暂时下线。\n\
         修复：WorkBuddy 5.11 客户端切号后不登录（同步新版根级 token、sessionState 与活跃身份）。\n\
         优化：默认窗口放大到 1240×760，首页一屏能看到更多平台。",
    ),
    (
        "0.2.2",
        "新增：Qoder CN 免费模型实时核对，从官方活动文档读取进行中的限时免费活动（如 HungerG）。\n\
         新增：各平台设置里可选客户端路径；首页公告支持从官网更新。\n\
         修复：ZCode 本机导入改用 Windows 凭据管理器里的密钥解密，失败时给出明确提示。\n\
         调整：平台设置入口移到头部，更新提示移到侧栏，Trae CN 图标换高清，Zcode 统一为 ZCode。",
    ),
];

fn notes_for(version: &str) -> Option<&'static str> {
    NOTES
        .iter()
        .find(|(v, _)| *v == version)
        .map(|(_, body)| *body)
}

/// 当前版本有更新说明且还没发过时，写入应用内提醒。
pub fn publish_if_new(app: &AppHandle) -> Result<(), String> {
    let version = env!("CARGO_PKG_VERSION");
    let Some(body) = notes_for(version) else {
        return Ok(());
    };
    let state = app.state::<AppState>();
    let already = state
        .config
        .lock()
        .map(|cfg| cfg.release_notes_version.as_deref() == Some(version))
        .unwrap_or(false);
    if already {
        return Ok(());
    }
    notifications::publish(
        app,
        NoticeKind::Ok,
        &format!("v{version} 更新说明"),
        body,
        Some(format!("release-notes-{version}")),
    )?;
    state.update_config(|cfg| {
        cfg.release_notes_version = Some(version.to_string());
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn 当前版本必须有更新说明() {
        assert!(
            super::notes_for(env!("CARGO_PKG_VERSION")).is_some(),
            "发版前忘写 release_notes::NOTES"
        );
    }
}