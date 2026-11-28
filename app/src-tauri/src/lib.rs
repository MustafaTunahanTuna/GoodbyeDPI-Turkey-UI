mod conpty;
mod runner;
mod tray;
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
        // Tek örnek; ilk eklenti olmalı. İkinci açılış (o da yönetici olarak açılır, aynı
        // bütünlük düzeyi) mevcut pencereyi öne getirir ve kendisi hemen çıkar.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::show_main_window(app);
        }))
        .manage(Runner::new())
        .invoke_handler(tauri::generate_handler![start, stop, status])
        .setup(|app| {
            // Tepsi kurulamazsa uygulama yine açılır; o zaman pencere kapatma, eskisi gibi,
            // goodbyedpi.exe'yi durdurup uygulamayı kapatır (bkz. `tray::is_active`). Konsol
            // olmadığı için (GUI alt sistemi) hata ayrıca yazdırılmaz.
            let _ = tray::create(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != tray::MAIN_WINDOW {
                return;
            }
            let app = window.app_handle();
            match event {
                // X / Alt+F4: tepsideyken kapatma yerine gizle; görev çubuğundan da kalkar.
                WindowEvent::CloseRequested { api, .. } => {
                    if tray::is_active(app) {
                        api.prevent_close();
                        let _ = window.hide();
                    } else {
                        window.state::<Runner>().shutdown();
                    }
                }
                // Küçültme: Windows'ta WM_SIZE (SIZE_MINIMIZED) her zaman Resized olarak gelir
                // ve bu anda pencere zaten küçültülmüştür (IsIconic). Gizle; geri getirirken
                // `tray::show_main_window` küçültmeyi de kaldırır.
                WindowEvent::Resized(_)
                    if tray::is_active(app) && window.is_minimized().unwrap_or(false) =>
                {
                    let _ = window.hide();
                }
                _ => {}
            }
        })
        .build(tauri::generate_context!())
        .expect("Tauri uygulaması oluşturulamadı");

    app.run(|handle, event| {
        // Güvenlik ağı: çıkış hangi yoldan gelirse gelsin goodbyedpi.exe durdurulur
        // ("Çıkış" menüsü zaten durdurmuş olur; ikinci çağrı bir şey yapmaz).
        if let RunEvent::Exit = event {
            handle.state::<Runner>().shutdown();
        }
    });
}
