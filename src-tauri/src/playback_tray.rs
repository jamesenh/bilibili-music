//! 维护 Windows 托盘和 macOS 菜单栏入口，播放动作始终转交主窗口的同一个播放器。

use std::time::Duration;

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, WindowEvent, Wry,
};

use crate::tray_state::TrayPlayback;

/// 固定托盘标识，窗口只有在图标创建成功后才允许后台留存。
const TRAY_ID: &str = "player";

/// 持有可变的原生菜单项，播放时无需反复销毁用户正在操作的菜单。
struct Controls {
    /// 只读的播放状态、分 P 曲名与作者。
    summary: MenuItem<Wry>,
    /// 根据真实播放状态切换的主操作。
    toggle: MenuItem<Wry>,
    /// 队列为空时禁用的上一首操作。
    previous: MenuItem<Wry>,
    /// 队列为空时禁用的下一首操作。
    next: MenuItem<Wry>,
    /// 显示静音动作及保留音量的菜单项。
    mute: MenuItem<Wry>,
}

/// 恢复同一个主窗口及其播放队列，也处理从最小化状态进入后台的情况。
///
/// # Errors
/// 主窗口已销毁或系统拒绝显示、还原或聚焦时返回窗口错误。
pub fn show_main_window(app: &AppHandle) -> tauri::Result<()> {
    let window = app
        .get_webview_window("main")
        .ok_or(tauri::Error::WindowNotFound)?;
    window.show()?;
    if window.is_minimized()? {
        window.unminimize()?;
    }
    window.set_focus()
}

/// 先让播放器保存最新位置；WebView 异常或尚未启动时也必须能从托盘彻底退出。
fn request_exit(app: &AppHandle) {
    if app.emit_to("main", "playback-control", "quit").is_err() {
        app.exit(0);
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        handle.exit(0);
    });
}

/// 菜单事件在应用内全局分发，只接受本托盘创建的固定操作标识。
fn handle_menu(app: &AppHandle, event: tauri::menu::MenuEvent) {
    match event.id().as_ref() {
        "player-show" => {
            let _ = show_main_window(app);
        }
        "player-quit" => request_exit(app),
        id => {
            let Some(
                action @ ("previous" | "toggle" | "next" | "mute" | "volumeUp" | "volumeDown"),
            ) = id.strip_prefix("player-")
            else {
                return;
            };
            let _ = app.emit_to("main", "playback-control", action);
        }
    }
}

/// 仅在系统图标仍可用于恢复窗口且隐藏成功时阻止关闭，否则保留原生关闭行为。
pub(crate) fn handle_window(window: &tauri::Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label() == "main"
            && window.app_handle().tray_by_id(TRAY_ID).is_some()
            && window.hide().is_ok()
        {
            api.prevent_close();
        }
    }
}

/// 在 macOS 上点击 Dock 可再次显示隐藏窗口。
#[cfg(target_os = "macos")]
pub(crate) fn handle_macos_event(app: &AppHandle, event: tauri::RunEvent) {
    if let tauri::RunEvent::Reopen {
        has_visible_windows: false,
        ..
    } = event
    {
        let _ = show_main_window(app);
    }
}

/// 默认的 macOS 退出项直接调用系统 terminate，改用托盘的退出事件以便先保存最后一次播放位置。
///
/// # Errors
/// 原生菜单读写失败时保留系统退出入口，不影响托盘和窗口播放。
fn route_macos_quit(app: &AppHandle) -> tauri::Result<()> {
    let Some(menu) = app.menu() else {
        return Ok(());
    };
    let items = menu.items()?;
    let Some(application) = items.first().and_then(|item| item.as_submenu()) else {
        return Ok(());
    };
    // 仅替换应用子菜单末尾与原生退出项匹配的条目，保留 Tauri 的编辑、窗口和服务菜单。
    let entries = application.items()?;
    let Some(original) = entries
        .last()
        .and_then(|item| item.as_predefined_menuitem())
    else {
        return Ok(());
    };
    if original.text()? != PredefinedMenuItem::quit(app, None)?.text()? {
        return Ok(());
    }
    let quit = MenuItem::with_id(app, "player-quit", "退出 BiliMusic", true, Some("Cmd+Q"))?;
    application.append(&quit)?;
    application.remove(original)
}

/// 创建原生托盘，Windows 左键还原、中键切换播放，macOS 保留左键打开菜单的系统习惯。
///
/// # Errors
/// 任一原生菜单项或图标创建失败时交给启动层降级，不影响窗口内播放。
pub(crate) fn install(app: &AppHandle) -> tauri::Result<()> {
    let item = |action: &str, text: &str, enabled: bool| {
        MenuItem::with_id(app, format!("player-{action}"), text, enabled, None::<&str>)
    };
    let controls = Controls {
        summary: item("summary", "队列为空", false)?,
        previous: item("previous", "上一首", false)?,
        toggle: item("toggle", "播放", false)?,
        next: item("next", "下一首", false)?,
        mute: item("mute", "静音", true)?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &controls.summary,
            &PredefinedMenuItem::separator(app)?,
            &controls.previous,
            &controls.toggle,
            &controls.next,
            &PredefinedMenuItem::separator(app)?,
            &item("volumeUp", "提高音量 5%", true)?,
            &item("volumeDown", "降低音量 5%", true)?,
            &controls.mute,
            &PredefinedMenuItem::separator(app)?,
            &item("show", "显示主窗口", true)?,
            &item("quit", "退出 BiliMusic", true)?,
        ],
    )?;
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon(tauri::include_image!("icons/64x64.png"))
        .tooltip("BiliMusic")
        .menu(&menu)
        .on_menu_event(handle_menu);
    #[cfg(target_os = "windows")]
    let builder = builder
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
            // 只处理松开事件，防止按下和松开各切换一次。
            if let TrayIconEvent::Click {
                button,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                match button {
                    MouseButton::Left => {
                        let _ = show_main_window(app);
                    }
                    MouseButton::Middle => {
                        let _ = app.emit_to("main", "playback-control", "toggle");
                    }
                    MouseButton::Right => {}
                }
            }
        });
    builder.build(app)?;
    app.manage(controls);
    if cfg!(target_os = "macos") && route_macos_quit(app).is_err() {
        eprintln!("系统退出菜单未能接入播放进度保存，请从菜单栏图标退出");
    }
    Ok(())
}

/// 原位同步菜单与悬停提示，托盘不可用时返回空值，让标题栏维持直接关闭的提示。
pub(crate) fn sync(app: &AppHandle, state: &TrayPlayback) -> Option<&'static str> {
    let controls = app.try_state::<Controls>()?;
    let tray = app.tray_by_id(TRAY_ID)?;
    let summary = state.summary();
    // 菜单把单个 & 识别为助记符前缀，提示气泡则按原文展示。
    let _ = controls.summary.set_text(summary.replace('&', "&&"));
    let _ = controls.previous.set_enabled(state.has_tracks);
    let _ = controls.next.set_enabled(state.has_tracks);
    let _ = controls
        .toggle
        .set_enabled(state.has_tracks && !state.resolving);
    let _ = controls
        .toggle
        .set_text(if state.playing { "暂停" } else { "播放" });
    let mute = if state.muted {
        "取消静音"
    } else {
        "静音"
    };
    let _ = controls
        .mute
        .set_text(format!("{mute}（音量 {}%）", state.volume.min(100)));
    let _ = tray.set_tooltip(Some(format!("BiliMusic · {summary}")));
    Some(std::env::consts::OS)
}
