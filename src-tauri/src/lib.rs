pub mod config;
pub mod manager;
pub mod ports;
pub mod process;
pub mod status;
pub mod task;
#[cfg(test)]
mod test_support;

use std::{path::PathBuf, sync::Arc, thread, time::Duration};

use tauri::{AppHandle, Emitter, Manager as _, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;

use manager::{Manager, View};
use ports::Owner;

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

type Servers<'a> = State<'a, Arc<Manager>>;

// `async` runs a command off the main thread, so slow ones don't freeze the window.

#[tauri::command(async)]
fn list_servers(servers: Servers) -> Result<View, String> {
    servers.refresh()
}

#[tauri::command(async)]
fn start_server(servers: Servers, id: &str) -> Result<(), String> {
    servers.start(id)
}

#[tauri::command(async)]
fn stop_server(servers: Servers, id: &str) -> Result<(), String> {
    servers.stop(id)
}

#[tauri::command(async)]
fn get_port_owner(servers: Servers, id: &str) -> Result<Option<Owner>, String> {
    servers.port_owner(id)
}

#[tauri::command(async)]
fn stop_port_owner(servers: Servers, id: &str, pid: u32) -> Result<(), String> {
    servers.stop_port_owner(id, pid)
}

#[tauri::command(async)]
fn get_logs(servers: Servers, id: &str) -> Result<Vec<String>, String> {
    servers.logs(id)
}

#[tauri::command(async)]
fn open_server(app: AppHandle, servers: Servers, id: &str) -> Result<(), String> {
    app.opener()
        .open_url(servers.url(id)?, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn open_config(app: AppHandle, servers: Servers) -> Result<(), String> {
    app.opener()
        // Named because .json often has no default app, and Windows would then ask for one.
        .open_path(servers.config_path().to_string_lossy(), Some("notepad"))
        .map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn reload_config(servers: Servers) -> Result<View, String> {
    servers.reload_config()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Has to be the first plugin. A second launch shows the window that is already open.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // SERVER_HOME_CONFIG is for trying the app without touching the real config.
            let config = match std::env::var_os("SERVER_HOME_CONFIG") {
                Some(path) => PathBuf::from(path),
                None => app.path().app_config_dir()?.join("servers.json"),
            };
            let handle = app.handle().clone();
            let servers = Arc::new(Manager::new(config, move |view| {
                let _ = handle.emit("server-status", view);
            }));
            app.manage(servers.clone());
            thread::spawn(move || {
                loop {
                    if let Err(e) = servers.refresh() {
                        eprintln!("{e}");
                    }
                    thread::sleep(REFRESH_INTERVAL);
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Stay open, showing "Stopping…", until every server has stopped: stop commands
                // such as Docker's only work while the app is alive.
                api.prevent_close();
                let app = window.app_handle().clone();
                thread::spawn(move || {
                    if app.state::<Arc<Manager>>().close() {
                        app.exit(0);
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_servers,
            start_server,
            stop_server,
            get_port_owner,
            stop_port_owner,
            get_logs,
            open_server,
            open_config,
            reload_config
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
