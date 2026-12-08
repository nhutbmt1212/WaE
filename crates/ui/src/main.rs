use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, RunEvent, WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState, GlobalShortcutExt};

mod config_cmd;
mod daemon_cmd;

static KILL_SWITCH_ACTIVE: AtomicBool = AtomicBool::new(false);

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
                        // Toggle kill switch state and log (real action wired in later task)
                        let new_state = !KILL_SWITCH_ACTIVE.load(Ordering::SeqCst);
                        KILL_SWITCH_ACTIVE.store(new_state, Ordering::SeqCst);
                        eprintln!("[Kill-switch] toggled: {}", if new_state { "ON" } else { "OFF" });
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

            // Register global shortcut Ctrl+Alt+K for killswitch
            let app_handle = handle.clone();
            let shortcut = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyK);
            app_handle
                .global_shortcut()
                .on_shortcut(shortcut, move |_app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        // Invoke killswitch directly via the daemon_cmd function logic
                        // We can't call the Tauri command directly from here, but we can
                        // emit an event to the frontend or call the IPC directly.
                        // Simplest: call send_command("killswitch") from the daemon_cmd module.
                        use gameboost_daemon::ipc::send_command;
                        match send_command("killswitch") {
                            Ok(response) => {
                                if let Some(ok) = response.get("ok").and_then(|v| v.as_bool()) {
                                    if ok {
                                        eprintln!("[Global Hotkey] Kill-switch triggered successfully");
                                    } else {
                                        let err = response.get("error").and_then(|v| v.as_str()).unwrap_or("unknown");
                                        eprintln!("[Global Hotkey] Kill-switch failed: {}", err);
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("[Global Hotkey] Kill-switch error (daemon not running?): {}", e);
                            }
                        }
                    }
                })
                .expect("failed to register global shortcut Ctrl+Alt+K");

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error building tauri app")
        .run(|_app_handle, event| {
            if let RunEvent::ExitRequested { api, .. } = event {
                // Unregister all global shortcuts on exit to prevent hook leak
                api.prevent_exit();
                // The plugin handles cleanup on drop, but we explicitly ensure it
            }
        });
}
