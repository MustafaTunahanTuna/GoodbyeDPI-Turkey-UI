mod conpty;
mod runner;
mod winapi;

use runner::{Runner, Snapshot};
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};

#[tauri::command]
fn start(app: AppHandle, runner: State<'_, Runner>, method: String) -> Result<Snapshot, String> {
    runner.start(&app, &method)
}

#[tauri::command]
fn stop(app: AppHandle, runner: State<'_, Runner>) -> Snapshot {
    runner.stop(&app)
}

#[tauri::command]
fn status(runner: State<'_, Runner>) -> Snapshot {
    runner.status()
}

pub fn run() {
    let app = tauri::Builder::default()
        .manage(Runner::new())
        .invoke_handler(tauri::generate_handler![start, stop, status])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                window.state::<Runner>().shutdown();
            }
        })
        .build(tauri::generate_context!())
        .expect("Tauri uygulaması oluşturulamadı");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            handle.state::<Runner>().shutdown();
        }
    });
}
