#![windows_subsystem = "windows"]

mod app;
mod audio;
mod discovery;
mod install;
mod link;
#[cfg(test)]
mod loop_test;
mod package;
mod settings;
mod transport;
mod update;
mod windows;

use anyhow::{Context, Result};
use app::{App, Command};
use std::{
    env,
    sync::mpsc,
    time::{Duration, Instant},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::{Window, WindowBuilder},
};
use tray_icon::{
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
};
use wry::{WebContext, WebView, WebViewBuilder};

const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba"));

fn main() {
    if let Err(e) = run() {
        let text: Vec<_> = format!("EarLink 无法启动\n{e:#}\0")
            .encode_utf16()
            .collect();
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                std::ptr::null(),
                0x10,
            );
        }
    }
}

fn run() -> Result<()> {
    let exe = env::current_exe()?;
    let stem = exe
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let flag = |s: &str| env::args_os().any(|a| a == s);
    let source = flag("--source") || stem.contains("-source-");
    if stem.contains("setup") || flag("--install") || flag("--apply-update") {
        return install::run(&exe, source, flag("--apply-update"), flag("--stage-only"));
    }
    if !windows::single_instance()? {
        return Ok(());
    }
    if flag("--installed") {
        windows::set_autostart(true)?;
    }
    let app = App::new(source)?;
    desktop(app, flag("--tray"))
}

fn create_view(window: &Window, tx: mpsc::Sender<Command>) -> Result<WebView> {
    let mut ctx = WebContext::new(Some(settings::dir()?.join("WebView")));
    WebViewBuilder::new_with_web_context(&mut ctx)
        .with_html(include_str!("panel.html"))
        .with_navigation_handler(|uri| uri == "about:blank" || uri.starts_with("data:text/html"))
        .with_ipc_handler(move |request| {
            if let Ok(cmd) = serde_json::from_str(request.body()) {
                let _ = tx.send(cmd);
            }
        })
        .build(window)
        .context("无法打开控制面板，请安装 Microsoft Edge WebView2 运行时")
}

fn desktop(mut app: App, hidden: bool) -> Result<()> {
    let events = EventLoop::new();
    let icon = tao::window::Icon::from_rgba(ICON.to_vec(), 64, 64)?;
    let win = WindowBuilder::new()
        .with_title("EarLink  ·  耳机共享")
        .with_window_icon(Some(icon))
        .with_visible(false)
        .with_inner_size(LogicalSize::new(840., 610.))
        .with_min_inner_size(LogicalSize::new(750., 535.))
        .build(&events)?;
    let menu = Menu::new();
    let open = MenuItem::new("打开 EarLink", true, None);
    let connect = MenuItem::new("连接", true, None);
    let mic = CheckMenuItem::new("回传麦克风", false, false, None);
    let startup = CheckMenuItem::new("开机启动", true, app.startup, None);
    let updates = MenuItem::new("检查更新…", true, None);
    let quit = MenuItem::new("退出", true, None);
    menu.append_items(&[
        &open,
        &PredefinedMenuItem::separator(),
        &connect,
        &mic,
        &startup,
        &updates,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(tray_icon::Icon::from_rgba(ICON.to_vec(), 64, 64)?)
        .with_tooltip("EarLink")
        .build()?;
    let (tx, rx) = mpsc::channel();
    let mut view = None;
    if !hidden {
        view = Some(create_view(&win, tx.clone())?);
        win.set_visible(true);
    }
    let mut latest = String::new();
    let mut tooltip = String::new();
    let mut next_tick = Instant::now();
    events.run(move |event, _, control| {
        if matches!(
            event,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
        ) {
            win.set_visible(false);
            view.take();
            latest.clear();
        }
        if matches!(event, Event::MainEventsCleared) && Instant::now() >= next_tick {
            if let Err(e) = app.update() {
                app.alert = format!("{e:#}")
            }
            for cmd in rx.try_iter() {
                if cmd.action == "applyUpdate" {
                    match app.updater.install() {
                        Ok(()) => {
                            *control = ControlFlow::Exit;
                            return;
                        }
                        Err(e) => app.updater.error(&e),
                    }
                    continue;
                }
                if cmd.action == "ready" {
                    latest.clear()
                }
                if cmd.action == "hide" {
                    win.set_visible(false);
                    view.take();
                    latest.clear();
                } else {
                    app.dispatch(cmd)
                }
            }
            for ev in TrayIconEvent::receiver().try_iter() {
                if matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    app.show = true
                }
            }
            for ev in MenuEvent::receiver().try_iter() {
                let id = &ev.id;
                if id == quit.id() {
                    *control = ControlFlow::Exit;
                    return;
                }
                let action = if id == open.id() {
                    app.show = true;
                    continue;
                } else if id == startup.id() {
                    "startup"
                } else if id == updates.id() {
                    app.show = true;
                    "checkUpdate"
                } else if id == mic.id() {
                    "talk"
                } else if id == connect.id() {
                    if app.cfg.active {
                        "stop"
                    } else {
                        "start"
                    }
                } else {
                    continue;
                };
                app.dispatch(Command {
                    action: action.into(),
                    ..Default::default()
                });
            }
            if windows::take_show_request() || app.show {
                app.show = false;
                if view.is_none() {
                    match create_view(&win, tx.clone()) {
                        Ok(v) => view = Some(v),
                        Err(e) => app.alert = format!("{e:#}"),
                    }
                }
                win.set_minimized(false);
                win.set_visible(true);
                win.set_focus();
            }
            let st = &app.state;
            let update_label = match app.updater.phase {
                "available" => "发现新版…",
                "ready" => "安装更新…",
                "checking" => "正在检查更新…",
                "downloading" => "正在下载更新…",
                _ => "检查更新…",
            };
            if updates.text() != update_label {
                updates.set_text(update_label)
            }
            let label = if st.mic {
                "麦克风已接通"
            } else if st.phase == "online" {
                "已连接"
            } else if app.cfg.active {
                if app.cfg.source {
                    "等待连接"
                } else {
                    "连接中"
                }
            } else {
                "未连接"
            };
            let tip = format!(
                "EarLink · {} · {label} {}",
                if app.cfg.source {
                    "发声端"
                } else {
                    "耳机端"
                },
                st.peer.chars().take(32).collect::<String>()
            );
            if tip != tooltip {
                let _ = tray.set_tooltip(Some(&tip));
                tooltip = tip;
                connect.set_text(match (app.cfg.source, app.cfg.active) {
                    (true, true) => "停止共享",
                    (true, false) => "开启共享",
                    (false, true) => "断开连接",
                    (false, false) => "连接发声电脑",
                });
            }
            if mic.is_enabled() != app.can_talk() {
                mic.set_enabled(app.can_talk())
            }
            if mic.is_checked() != st.mic {
                mic.set_checked(st.mic)
            }
            if startup.is_checked() != app.startup {
                startup.set_checked(app.startup)
            }
            if let Some(web) = &view {
                let data = app.view();
                if latest != data {
                    let _ = web.evaluate_script(&format!("window.render?.({data})"));
                    latest = data;
                }
            }
            next_tick =
                Instant::now() + Duration::from_millis(if view.is_some() { 125 } else { 350 });
        }
        *control = ControlFlow::WaitUntil(next_tick);
    })
}
