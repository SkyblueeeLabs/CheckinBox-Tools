//! Windows 托盘的窗口导航和后台操作。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::commands::{self, AppState};
use crate::core::config::{LightweightStyle, WindowMode};
use crate::notifications::{self, NoticeKind};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowRequest {
    Close,
    Notices,
    Logs,
    Settings,
}

struct TrayState {
    notices: MenuItem<tauri::Wry>,
    checkin: MenuItem<tauri::Wry>,
    sync: MenuItem<tauri::Wry>,
    pending: Mutex<Option<WindowRequest>>,
}

/// 窗口生命周期状态（轻量模式后台防退出 / 重建后跳过启动页）。
#[derive(Default)]
pub struct WindowState {
    background: AtomicBool,
    reopened_main: AtomicBool,
}

pub fn is_lightweight_background(app: &AppHandle) -> bool {
    app.try_state::<WindowState>()
        .map(|s| s.background.load(Ordering::SeqCst))
        .unwrap_or(false)
}

pub fn take_main_reopened(app: &AppHandle) -> bool {
    app.try_state::<WindowState>()
        .map(|s| s.reopened_main.swap(false, Ordering::SeqCst))
        .unwrap_or(false)
}

fn set_background(app: &AppHandle, value: bool) {
    if let Some(state) = app.try_state::<WindowState>() {
        state.background.store(value, Ordering::SeqCst);
    }
}

fn persist_last_window_mode(app: &AppHandle, mode: WindowMode) {
    if let Some(state) = app.try_state::<AppState>() {
        let _ = state.update_config(|config| {
            config.last_window_mode = mode;
            Ok(())
        });
    }
}

fn last_window_mode(app: &AppHandle) -> WindowMode {
    app.try_state::<AppState>()
        .map(|state| state.config.lock().unwrap().last_window_mode)
        .unwrap_or_default()
}

fn on_main_thread(app: &AppHandle, f: impl FnOnce(AppHandle) + Send + 'static) {
    let app = app.clone();
    let handle = app.clone();
    let _ = handle.run_on_main_thread(move || f(app));
}

fn create_main_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .or_else(|| app.config().app.windows.first())
        .cloned()
        .expect("tauri.conf.json 缺少主窗口配置");
    config.label = "main".to_string();
    let window = WebviewWindowBuilder::from_config(app, &config)?
        .visible(false)
        .build()?;
    if let Some(state) = app.try_state::<WindowState>() {
        state.reopened_main.store(true, Ordering::SeqCst);
    }
    Ok(window)
}

fn create_mini_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let (width, height) = crate::core::platform::window::mini_window_size();
    WebviewWindowBuilder::new(app, "mini", WebviewUrl::App("mini.html".into()))
        .title("CheckinBox · 轻量模式")
        .inner_size(width, height)
        .min_inner_size(width, height)
        .resizable(false)
        .maximizable(false)
        .center()
        .visible(false)
        .build()
}

fn show_window(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// 显示完整主窗口（不存在时按原窗口配置重建）。
pub fn show_main_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        set_background(app, false);
        persist_last_window_mode(app, WindowMode::Main);
        if let Some(mini) = app.get_webview_window("mini") {
            let _ = mini.destroy();
        }
        window.show()?;
        window.unminimize()?;
        window.set_focus()?;
        return Ok(());
    }
    on_main_thread(app, |app| {
        let window = match app.get_webview_window("main") {
            Some(w) => w,
            None => match create_main_window(&app) {
                Ok(w) => w,
                Err(err) => {
                    eprintln!("重建主窗口失败：{err}");
                    return;
                }
            },
        };
        set_background(&app, false);
        persist_last_window_mode(&app, WindowMode::Main);
        if let Some(mini) = app.get_webview_window("mini") {
            let _ = mini.destroy();
        }
        show_window(&window);
    });
    Ok(())
}

/// 显示迷你状态窗（不存在时创建；最小化时恢复显示）。
pub fn show_mini_window(app: &AppHandle) -> tauri::Result<()> {
    if let Some(mini) = app.get_webview_window("mini") {
        set_background(app, true);
        persist_last_window_mode(app, WindowMode::Mini);
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.destroy();
        }
        show_window(&mini);
        return Ok(());
    }
    on_main_thread(app, |app| {
        set_background(&app, true);
        persist_last_window_mode(&app, WindowMode::Mini);
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.destroy();
        }
        let mini = match app.get_webview_window("mini") {
            Some(w) => w,
            None => match create_mini_window(&app) {
                Ok(w) => w,
                Err(err) => {
                    eprintln!("创建迷你状态窗失败：{err}");
                    return;
                }
            },
        };
        show_window(&mini);
    });
    Ok(())
}

/// 打开上次记住的界面形态（托盘点击 / 再次启动程序）。
pub fn show_last_window(app: &AppHandle) -> tauri::Result<()> {
    match last_window_mode(app) {
        WindowMode::Mini => show_mini_window(app),
        WindowMode::Main => show_main_window(app),
    }
}

/// 进入轻量模式：销毁完整窗口，按档位决定是否保留迷你状态窗。
pub fn enter_lightweight(app: &AppHandle, style: LightweightStyle) {
    if style == LightweightStyle::Mini {
        let _ = show_mini_window(app);
        return;
    }
    on_main_thread(app, move |app| {
        set_background(&app, true);
        if let Some(main) = app.get_webview_window("main") {
            let _ = main.destroy();
        }
        if let Some(mini) = app.get_webview_window("mini") {
            let _ = mini.destroy();
        }
    });
}

// 先保留操作，再通知 Webview。刚启动时前端还没注册监听，也能读到操作。
pub fn request_window(app: &AppHandle, request: WindowRequest) {
    *app.state::<TrayState>().pending.lock().unwrap() = Some(request);
    let _ = app.emit("window-requested", ());
}

#[tauri::command]
pub async fn take_window_request(app: AppHandle) -> Option<WindowRequest> {
    app.state::<TrayState>().pending.lock().unwrap().take()
}

pub fn update_unread(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        // 启动早期（托盘还没建好）也可能触发刷新，这里不能 panic
        let Some(tray_state) = handle.try_state::<TrayState>() else {
            return;
        };
        let Ok(count) = handle.state::<AppState>().inbox.unread_count() else {
            return;
        };
        let (label, tooltip) = if count == 0 {
            ("应用内提醒".to_string(), "CheckinBox".to_string())
        } else {
            (
                format!("应用内提醒（{count} 条未读）"),
                format!("CheckinBox · {count} 条未读提醒"),
            )
        };
        let _ = tray_state.notices.set_text(label);
        if let Some(tray) = handle.tray_by_id("main") {
            let _ = tray.set_tooltip(Some(tooltip));
        }
    });
}

#[derive(Clone, Copy)]
enum TrayTask {
    Checkin,
    Sync,
}

impl TrayTask {
    fn label(self) -> &'static str {
        match self {
            Self::Checkin => "立即签到全部账号",
            Self::Sync => "立即同步账号数据",
        }
    }

    fn menu_item(self, tray: &TrayState) -> &MenuItem<tauri::Wry> {
        match self {
            Self::Checkin => &tray.checkin,
            Self::Sync => &tray.sync,
        }
    }

    fn set_running(self, app: &AppHandle, running: bool) {
        let tray = app.state::<TrayState>();
        let item = self.menu_item(&tray);
        let label = match (self, running) {
            (Self::Checkin, true) => "正在签到…",
            (Self::Sync, true) => "正在同步…",
            (_, false) => self.label(),
        };
        let _ = item.set_text(label);
        let _ = item.set_enabled(!running);
    }

    async fn run(
        self,
        app: &AppHandle,
        state: State<'_, AppState>,
    ) -> Result<(NoticeKind, String), String> {
        let summary = match self {
            Self::Checkin => commands::checkin_all_inner(app, &state).await?,
            Self::Sync => commands::sync_now_inner(app, &state).await?,
        };
        Ok((summary.kind, summary.message))
    }

    fn start(self, app: &AppHandle) {
        self.set_running(app, true);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let (kind, message) = self
                .run(&app, app.state())
                .await
                .unwrap_or_else(|err| (NoticeKind::Err, err));
            if let Err(err) = notifications::publish(&app, kind, self.label(), &message, None) {
                eprintln!("{err}");
                request_window(&app, WindowRequest::Notices);
                let _ = show_main_window(&app);
            }
            self.set_running(&app, false);
        });
    }
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    app.manage(WindowState::default());
    let show = MenuItem::with_id(app, "show", "打开界面", true, None::<&str>)?;
    let show_full = MenuItem::with_id(app, "show_full", "打开完整界面", true, None::<&str>)?;
    let notices = MenuItem::with_id(app, "notices", "应用内提醒", true, None::<&str>)?;
    let logs = MenuItem::with_id(app, "logs", "签到记录", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "设置", true, None::<&str>)?;
    let light_mini = MenuItem::with_id(
        app,
        "light_mini",
        "进入轻量模式：迷你状态窗",
        true,
        None::<&str>,
    )?;
    let light_silent = MenuItem::with_id(
        app,
        "light_silent",
        "进入轻量模式：完全静默",
        true,
        None::<&str>,
    )?;
    let checkin = MenuItem::with_id(
        app,
        "checkin",
        TrayTask::Checkin.label(),
        true,
        None::<&str>,
    )?;
    let sync = MenuItem::with_id(app, "sync", TrayTask::Sync.label(), true, None::<&str>)?;
    let hide = MenuItem::with_id(app, "hide", "隐藏主窗口", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 CheckinBox", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &show_full,
            &notices,
            &logs,
            &settings,
            &PredefinedMenuItem::separator(app)?,
            &light_mini,
            &light_silent,
            &PredefinedMenuItem::separator(app)?,
            &checkin,
            &sync,
            &PredefinedMenuItem::separator(app)?,
            &hide,
            &quit,
        ],
    )?;

    app.manage(TrayState {
        notices,
        checkin,
        sync,
        pending: Mutex::new(None),
    });

    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("CheckinBox")
        .on_menu_event(|app, event| {
            let request = match event.id().as_ref() {
                "notices" => Some(WindowRequest::Notices),
                "logs" => Some(WindowRequest::Logs),
                "settings" => Some(WindowRequest::Settings),
                "show" => {
                    let _ = show_last_window(app);
                    return;
                }
                "show_full" => {
                    let _ = show_main_window(app);
                    return;
                }
                "light_mini" | "light_silent" => {
                    let style = if event.id().as_ref() == "light_mini" {
                        LightweightStyle::Mini
                    } else {
                        LightweightStyle::Silent
                    };
                    if let Some(state) = app.try_state::<AppState>() {
                        let _ = state.update_config(|config| {
                            config.lightweight_enabled = true;
                            config.lightweight_style = style;
                            Ok(())
                        });
                    }
                    enter_lightweight(app, style);
                    return;
                }
                "checkin" => return TrayTask::Checkin.start(app),
                "sync" => return TrayTask::Sync.start(app),
                "hide" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.hide();
                    } else if let Some(mini) = app.get_webview_window("mini") {
                        let _ = mini.destroy();
                    }
                    return;
                }
                "quit" => return app.exit(0),
                _ => return,
            };
            if let Some(request) = request {
                request_window(app, request);
            }
            let _ = show_main_window(app);
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = show_last_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    update_unread(app);
    Ok(())
}
