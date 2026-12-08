use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState, GlobalShortcutExt};

mod config_cmd;
mod daemon_cmd;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            config_cmd::get_config,
            config_cmd::save_config,
            config_cmd::add_game,
            config_cmd::remove_game,
            config_cmd::set_game_tiers,
            config_cmd::list_tiers,
            config_cmd::pick_game_exe,
            config_cmd::list_running_processes,
            daemon_cmd::daemon_status,
            daemon_cmd::killswitch,
            daemon_cmd::start_daemon,
            daemon_cmd::autostart_set,
            daemon_cmd::autostart_status,
            daemon_cmd::get_default_config_path,
        ])
        .setup(|app| {
            let handle = app.handle();

            // Create tray menu items
            let show_item = MenuItemBuilder::new("Show").id("show").build(handle)?;
            let kill_switch_item = MenuItemBuilder::new("Kill-switch")
                .id("kill-switch")
                .enabled(true)
                .build(handle)?;
            let exit_item = MenuItemBuilder::new("Exit").id("exit").build(handle)?;

            let tray_menu = MenuBuilder::new(handle)
                .items(&[&show_item, &kill_switch_item, &exit_item])
                .build()?;

            // Load tray icon from app icon resource (configured in tauri.conf.json bundle.icon)
            let icon = tauri::image::Image::from_app_icon_resource(32)?;

            // Shared killswitch handler (used by tray menu and global hotkey)
            // Runs on a background thread to avoid blocking the UI thread on blocking named-pipe I/O.
            let trigger_killswitch = || {
                std::thread::spawn(move || {
                    use gameboost_daemon::ipc::send_command;
                    match send_command("killswitch") {
                        Ok(response) => {
                            if let Some(ok) = response.get("ok").and_then(|v| v.as_bool()) {
                                if ok {
                                    eprintln!("[Kill-switch] triggered successfully via IPC");
                                } else {
                                    let err = response.get("error").and_then(|v| v.as_str()).unwrap_or("unknown");
                                    eprintln!("[Kill-switch] failed: {}", err);
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("[Kill-switch] error (daemon not running?): {}", e);
                        }
                    }
                });
            };

            // Build tray icon
            let _tray = TrayIconBuilder::new()
                .icon(icon)
                .menu(&tray_menu)
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                    }
                    "kill-switch" => {
                        trigger_killswitch();
                    }
                    "exit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        if let Some(window) = tray.app_handle().get_webview_window("main") {
                            let is_visible = window.is_visible().unwrap_or(false);
                            if is_visible {
                                let _ = window.hide();
                            } else {
                                let _ = window.show();
                                let _ = window.set_focus();
                            }
                        }
                    }
                })
                .build(app)?;

            // Handle window close event - hide to tray instead of exiting
            if let Some(window) = handle.get_webview_window("main") {
                let handle_clone = handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        if let Some(main_window) = handle_clone.get_webview_window("main") {
                            let _ = main_window.hide();
                        }
                    }
                });
            }

            // Register global shortcut Ctrl+Alt+K for killswitch (uses same handler as tray)
            let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyK);
            handle
                .global_shortcut()
                .on_shortcut(shortcut, move |_app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        trigger_killswitch();
                    }
                })
                .expect("failed to register global shortcut Ctrl+Alt+K");

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error building tauri app")
        .run(|_app_handle, _event| {
            // No ExitRequested handler — tauri-plugin-global-shortcut Drop handles unregistration on real exit
            // Removing prevent_exit() to allow clean app shutdown (tray Exit, system shutdown)
        });
}
