// QR Relay 桌面壳：托盘常驻 + 主窗口 + 收到二维码时弹出的置顶悬浮窗。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use qrrelayd::broadcast;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

mod autostart;

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn main() {
    // 打包/运维用：qrrelay-desktop --autostart-on|--autostart-off
    if let Some(flag) = std::env::args().find(|a| a.starts_with("--autostart-")) {
        let on = flag.ends_with("on");
        match autostart::set_enabled(on) {
            Ok(()) => println!("autostart {}", if on { "enabled" } else { "disabled" }),
            Err(e) => {
                eprintln!("autostart: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    tauri::Builder::default()
        .setup(|app| {
            // 显示端服务跑在进程内，窗口只是它的一个视图。
            let (tx, mut rx) = broadcast::channel(32);
            let args = qrrelayd::Args::default();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = qrrelayd::run_with_events(args, Some(tx)).await {
                    eprintln!("[daemon] 退出：{e}");
                }
            });

            // 主窗口：首次配对、设置与手动查看。
            let main = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::External("http://127.0.0.1:47654".parse()?),
            )
            .title("QR Relay · 显示端")
            .inner_size(620.0, 600.0)
            .min_inner_size(560.0, 540.0)
            .center()
            .build()?;

            // 悬浮窗：无边框、置顶、不进任务栏；收到新画面才显示。
            let overlay = WebviewWindowBuilder::new(
                app,
                "overlay",
                WebviewUrl::External("http://127.0.0.1:47654/overlay".parse()?),
            )
            .title("QR Relay · 悬浮显示")
            .inner_size(460.0, 560.0)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .visible(false)
            .build()?;

            if let Some(monitor) = overlay.current_monitor()? {
                let scale = monitor.scale_factor();
                let size = monitor.size();
                let w = size.width as f64 / scale;
                let h = size.height as f64 / scale;
                let x = (w - 460.0 - 24.0).max(0.0);
                let y = (h * 0.5 - 560.0 * 0.5).max(24.0);
                let _ = overlay.set_position(tauri::LogicalPosition::new(x, y));
            }

            // 主窗口关掉 = 收进托盘，不退出。
            let main_for_close = main.clone();
            main.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = main_for_close.hide();
                }
            });
            let overlay_for_close = overlay.clone();
            overlay.on_window_event(move |event| {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = overlay_for_close.hide();
                }
            });

            // 托盘菜单。
            let show_item = MenuItem::with_id(app, "show", "打开 QR Relay", true, None::<&str>)?;
            let autostart_item = CheckMenuItem::with_id(
                app,
                "autostart",
                "开机自启",
                true,
                autostart::enabled(),
                None::<&str>,
            )?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &autostart_item, &quit_item])?;
            TrayIconBuilder::with_id("qrrelay")
                .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "autostart" => {
                        let next = !autostart::enabled();
                        match autostart::set_enabled(next) {
                            Ok(()) => {
                                let _ = autostart_item.set_checked(next);
                            }
                            Err(e) => eprintln!("[autostart] {e}"),
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;

            // 显示事件：收到二维码 → 收起主窗口、弹出悬浮窗；过期/清除 → 收起悬浮窗。
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    match ev {
                        qrrelayd::Event::FrameShown { .. } => {
                            if let Some(main) = handle.get_webview_window("main") {
                                let _ = main.hide();
                            }
                            if let Some(overlay) = handle.get_webview_window("overlay") {
                                let _ = overlay.show();
                                let _ = overlay.set_always_on_top(true);
                            }
                        }
                        qrrelayd::Event::FrameCleared => {
                            if let Some(overlay) = handle.get_webview_window("overlay") {
                                let _ = overlay.hide();
                            }
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![hide_overlay])
        .build(tauri::generate_context!())
        .expect("启动 QR Relay 失败")
        .run(|app, event| {
            // 托盘应用没有 Dock 图标：再次打开 .app 时把主窗口叫出来。
            if matches!(event, tauri::RunEvent::Reopen { .. }) {
                show_main(app);
            }
        });
}

/// 悬浮窗里的 × 或点二维码：收起悬浮窗，回到默认状态。
#[tauri::command]
fn hide_overlay(app: tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.hide();
    }
    show_main(&app);
}
