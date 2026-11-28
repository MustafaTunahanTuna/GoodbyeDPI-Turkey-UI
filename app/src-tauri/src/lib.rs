mod autostart;
mod conpty;
mod http;
mod probe;
mod runner;
mod settings;
mod tray;
mod winapi;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use runner::{Caller, Runner, Snapshot, State as RunState};
use serde::Serialize;
use settings::{Launch, ProfileInfo, SaveError, Settings};
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};

/// Kayıtlı ayarlar ve dosya konumları. Ayarlar `%APPDATA%\<identifier>\settings.json`,
/// site listesi aynı klasörde `blacklist.txt`.
pub struct Store {
    config_dir: PathBuf,
    data_dir: PathBuf,
    settings: Mutex<Settings>,
    /// Açılışta ayar dosyası bozuk/geçersiz bulundu ve (kısmen) varsayılana döndü.
    repaired: bool,
}

impl Store {
    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn blacklist_path(&self) -> PathBuf {
        self.data_dir.join(settings::BLACKLIST_FILE)
    }
}

/// Ayarlardan başlatma planı. `write`: site listesi açıksa blacklist.txt yazılır ve goodbyedpi'a
/// (gerekirse 8.3 kısa) mutlak yolu verilir; değilse yalnız önizleme için yol hesaplanır.
fn configured_launch(store: &Store, settings: &Settings, write: bool) -> Result<Launch, String> {
    let use_list = settings.site_list.enabled;
    if !write || !use_list {
        let path = store.blacklist_path();
        return settings.launch(use_list.then_some(path.as_path()));
    }
    // Önce doğrula (boş liste dahil), sonra dosyayı yaz.
    settings.launch(Some(store.blacklist_path().as_path()))?;
    let path = settings::write_blacklist(&store.data_dir, &settings.site_list.domains)
        .map_err(|e| format!("Site listesi dosyası yazılamadı: {e}"))?;
    settings.launch(Some(winapi::short_path(&path).as_path()))
}

/// Kayıtlı ayarlarla başlatır (arayüz şalteri, tepsi, sınak sonrası geri yükleme aynı yol).
pub(crate) fn start_configured(app: &AppHandle, caller: Caller) -> Result<Snapshot, String> {
    let store = app.state::<Store>();
    let settings = store.settings().clone();
    let launch = configured_launch(&store, &settings, true)?;
    app.state::<Runner>().start(app, launch, caller)
}

/// Tepsideki "Başlat": başlatma öncesi hata (ör. boş site listesi) hata durumu olarak yayılır ve
/// görünsün diye pencere gösterilir.
pub(crate) fn start_from_tray(app: &AppHandle) {
    if let Err(message) = start_configured(app, Caller::User) {
        let runner = app.state::<Runner>();
        if !runner.is_locked() {
            runner.fail(app, message);
        }
        tray::show_main_window(app);
    }
}

/// `get_settings` / `save_settings` dönüşü.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    settings: Settings,
    /// GoodbyeDPI şu an kayıtlı ayarlardan farklı bir komutla çalışıyor.
    restart_needed: bool,
    blacklist_path: String,
    /// Açılışta ayar dosyası bozuktu; varsayılanlar kullanıldı.
    repaired: bool,
}

fn view(app: &AppHandle, store: &Store, settings: Settings) -> SettingsView {
    let restart_needed = match app.state::<Runner>().active_launch() {
        Some(active) => match configured_launch(store, &settings, false) {
            // Çalışan süreç kısa yolu almış olabilir: argümanları uzun yolla karşılaştır.
            Ok(next) => !next.same_effect(&with_long_blacklist(active, store)),
            Err(_) => true,
        },
        None => false,
    };
    SettingsView {
        settings,
        restart_needed,
        blacklist_path: store.blacklist_path().display().to_string(),
        repaired: store.repaired,
    }
}

fn with_long_blacklist(mut launch: Launch, store: &Store) -> Launch {
    if let Some(i) = launch.args.iter().position(|a| a == "--blacklist") {
        if let Some(path) = launch.args.get_mut(i + 1) {
            *path = store.blacklist_path().display().to_string();
        }
    }
    launch
}

/// Kayıtlı ayarlarla başlatır. Başlatma öncesi hata (ör. boş site listesi) hata durumu olur.
#[tauri::command]
fn start(app: AppHandle, runner: State<'_, Runner>) -> Result<Snapshot, String> {
    start_configured(&app, Caller::User).or_else(|message| {
        if runner.is_locked() {
            return Err(message);
        }
        runner.fail(&app, message);
        Ok(runner.status())
    })
}

#[tauri::command]
fn stop(app: AppHandle, runner: State<'_, Runner>) -> Snapshot {
    runner.stop(&app, Caller::User)
}

#[tauri::command]
fn status(runner: State<'_, Runner>) -> Snapshot {
    runner.status()
}

/// Durdur → durması bekle → kayıtlı ayarlarla başlat. Plan önce doğrulanır; geçersizse
/// çalışan süreç durdurulmaz.
#[tauri::command]
fn restart(
    app: AppHandle,
    store: State<'_, Store>,
    runner: State<'_, Runner>,
) -> Result<(), String> {
    if runner.is_locked() {
        return Err(runner::LOCKED_MESSAGE.into());
    }
    let settings = store.settings().clone();
    configured_launch(&store, &settings, false)?;
    let runner = runner.inner().clone();
    thread::spawn(move || {
        runner.stop(&app, Caller::User);
        let snap = runner.wait_for(Duration::from_secs(6), None, |s| {
            !matches!(
                s,
                RunState::Starting | RunState::Running | RunState::Stopping
            )
        });
        if snap.state == RunState::Error {
            runner.stop(&app, Caller::User);
        }
        let _ = start_configured(&app, Caller::User);
    });
    Ok(())
}

/// Ayarlar; `autostart` gerçek zamanlanmış görev durumundan okunur.
#[tauri::command]
async fn get_settings(app: AppHandle) -> Result<SettingsView, String> {
    let store = app.state::<Store>();
    let mut settings = store.settings().clone();
    settings.autostart = autostart::is_enabled();
    Ok(view(&app, &store, settings))
}

#[tauri::command]
async fn save_settings(app: AppHandle, settings: Settings) -> Result<SettingsView, SaveError> {
    let store = app.state::<Store>();
    let mut settings = settings.normalized();
    settings.validate().map_err(SaveError::fields)?;

    let actual = autostart::is_enabled();
    let mut autostart_error = None;
    if settings.autostart != actual {
        if let Err(e) = autostart::set(settings.autostart) {
            settings.autostart = actual;
            autostart_error = Some(e);
        }
    }

    settings::save(&store.config_dir, &settings)
        .map_err(|e| SaveError::general(format!("Ayarlar kaydedilemedi: {e}")))?;
    *store.settings() = settings.clone();

    if let Some(e) = autostart_error {
        let mut fields = settings::FieldErrors::new();
        fields.insert("autostart".into(), e);
        return Err(SaveError::fields(fields));
    }
    Ok(view(&app, &store, settings))
}

#[tauri::command]
fn list_profiles() -> Vec<ProfileInfo> {
    settings::profile_infos()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    profile_name: String,
    dns: Option<String>,
    mode: String,
    /// "goodbyedpi.exe ..." biçiminde tam komut.
    command: String,
}

/// Taslak ayarlardan oluşacak komut (dosya yazılmaz, kaydedilmez).
#[tauri::command]
fn preview_args(store: State<'_, Store>, settings: Settings) -> Result<Preview, SaveError> {
    let settings = settings.normalized();
    settings.validate().map_err(SaveError::fields)?;
    let launch = configured_launch(&store, &settings, false).map_err(|message| {
        let mut fields = settings::FieldErrors::new();
        fields.insert("siteList.domains".into(), message);
        SaveError::fields(fields)
    })?;
    Ok(Preview {
        command: format!("goodbyedpi.exe {}", launch.command_line()),
        profile_name: launch.profile_name,
        dns: launch.dns_label,
        mode: launch.mode_label,
    })
}

#[tauri::command]
fn probe_start(app: AppHandle, address: String) -> Result<probe::Report, String> {
    let settings = app.state::<Store>().settings().clone();
    probe::start(&app, &address, settings)
}

#[tauri::command]
fn probe_cancel(probe: State<'_, Arc<probe::Probe>>) {
    probe.cancel();
}

#[tauri::command]
fn probe_status(probe: State<'_, Arc<probe::Probe>>) -> Option<probe::Report> {
    probe.report()
}

fn wants_hidden<S: AsRef<str>>(args: &[S]) -> bool {
    args.iter().any(|a| a.as_ref() == autostart::HIDDEN_ARG)
}

pub fn run() {
    let app = tauri::Builder::default()
        // Tek örnek; ilk eklenti olmalı. İkinci açılış (o da yönetici olarak açılır, aynı
        // bütünlük düzeyi) mevcut pencereyi öne getirir ve kendisi hemen çıkar. `--hidden` ile
        // gelen ikinci açılış (ör. zamanlanmış görev) pencereyi açmaz.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !wants_hidden(&args) {
                tray::show_main_window(app);
            }
        }))
        .manage(Runner::new())
        .manage(Arc::new(probe::Probe::default()))
        .invoke_handler(tauri::generate_handler![
            start,
            stop,
            status,
            restart,
            get_settings,
            save_settings,
            list_profiles,
            preview_args,
            probe_start,
            probe_cancel,
            probe_status
        ])
        .setup(|app| {
            let handle = app.handle();
            let fallback = std::env::temp_dir().join("goodbyedpi-ui");
            let config_dir = handle.path().app_config_dir().unwrap_or(fallback.clone());
            let data_dir = handle.path().app_data_dir().unwrap_or(fallback);
            let loaded = settings::load(&config_dir);
            if loaded.repaired {
                // Onarılmış hâli hemen yaz; bozuk dosya settings.json.bak olarak durur.
                let _ = settings::save(&config_dir, &loaded.settings);
            }
            app.manage(Store {
                config_dir,
                data_dir,
                settings: Mutex::new(loaded.settings),
                repaired: loaded.repaired,
            });

            // Tepsi kurulamazsa uygulama yine açılır; o zaman pencere kapatma, eskisi gibi,
            // goodbyedpi.exe'yi durdurup uygulamayı kapatır (bkz. `tray::is_active`). Konsol
            // olmadığı için (GUI alt sistemi) hata ayrıca yazdırılmaz.
            let _ = tray::create(handle);

            // Pencere `visible: false` ile oluşur; `--hidden` yoksa (ya da tepsi yoksa) gösterilir.
            let args: Vec<String> = std::env::args().collect();
            if !wants_hidden(&args) || !tray::is_active(handle) {
                tray::show_main_window(handle);
            }

            // Uygulama taşındıysa "Windows ile başlat" görevini yeni yola güncelle.
            thread::spawn(autostart::refresh_if_moved);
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
                        window.state::<Arc<probe::Probe>>().cancel();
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
            handle.state::<Arc<probe::Probe>>().cancel();
            handle.state::<Runner>().shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_flag_detected() {
        assert!(wants_hidden(&["app.exe", "--hidden"]));
        assert!(!wants_hidden(&["app.exe"]));
        assert!(!wants_hidden(&["app.exe", "--hidden=1"]));
    }
}
