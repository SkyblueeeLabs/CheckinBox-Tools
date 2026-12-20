//! 窗口生命周期相关的平台事件处理。
//!
//! 主体窗口销毁 / 重建逻辑在 `tray.rs`，这里只收口跨平台差异：
//!   * 轻量模式下最后一个窗口被销毁时阻止应用自动退出；
//!   * macOS 点击 Dock 图标（Reopen）且没有可见窗口时重建主窗口；
//!   * 迷你状态窗的创建尺寸（macOS 标题栏会占用窗口高度）。

use tauri::AppHandle;

/// 迷你状态窗的创建尺寸（逻辑像素，宽 × 高）。
///
/// 布局实测内容区需要约 192 高，这里按 204 留余量。
/// macOS 上带标准标题栏创建窗口时，传入的尺寸会被当作整窗高度：
/// 实测请求 340×200 只有 340×168 的内容区，底部按钮行被裁切；
/// 所以 macOS 需要额外补上标题栏高度（实测 32），Windows 保持原尺寸。
pub fn mini_window_size() -> (f64, f64) {
    #[cfg(target_os = "macos")]
    {
        (340.0, 236.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        (340.0, 200.0)
    }
}

/// 处理 Tauri 运行事件（由 `lib.rs` 的 `.run(...)` 回调调用）。
pub fn on_run_event(app: &AppHandle, event: &tauri::RunEvent) {
    match event {
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            // code == None 表示“最后一个窗口关闭导致退出”；轻量模式后台要拦下来。
            // 用户主动退出走 app.exit(0)（code = Some(0)），不拦。
            if code.is_none() && crate::tray::is_lightweight_background(app) {
                api.prevent_exit();
            }
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !*has_visible_windows {
                let _ = crate::tray::show_last_window(app);
            }
        }
        _ => {}
    }
}
