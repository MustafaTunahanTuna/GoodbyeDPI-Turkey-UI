//! Sistem tepsisi: her zaman görünen ikon, durum ipucu, sol tık ile pencere göster/gizle ve
//! sağ tık menüsü (Başlat/Durdur, Pencereyi göster, Çıkış).
//!
//! Pencere kapatma ve küçültme uygulamayı kapatmaz, pencereyi gizler (bkz. `lib.rs`). Gerçek
//! çıkış yalnız menüdeki "Çıkış" ile olur: önce runner temiz durdurulur (Ctrl+C, sonra
//! öldürme), sonra uygulama kapanır.
//!
//! İkonlar `icons/tray/tray-{off,on}.svg` kaynaklarından önceden üretilmiş 16 ve 32 px PNG'lerdir
//! (derlemede üretilmez, exe'ye gömülür). Ekran ölçeğine göre biri seçilir.

use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::runner::{Caller, Runner, State};

pub const MAIN_WINDOW: &str = "main";

const TRAY_ID: &str = "main";
const ITEM_TOGGLE: &str = "toggle";
const ITEM_SHOW: &str = "show";
const ITEM_QUIT: &str = "quit";

const OFF_16: &[u8] = include_bytes!("../icons/tray/tray-off-16.png");
const OFF_32: &[u8] = include_bytes!("../icons/tray/tray-off-32.png");
const ON_16: &[u8] = include_bytes!("../icons/tray/tray-on-16.png");
const ON_32: &[u8] = include_bytes!("../icons/tray/tray-on-32.png");

/// Tepsi ikonu ve güncellenen menü öğesi. Yalnız tepsi kurulabildiyse yönetilir
/// (`app.try_state::<Tray>()`); kurulamadıysa pencere kapatma eski davranışa döner.
pub struct Tray {
    icon: TrayIcon<Wry>,
    toggle: MenuItem<Wry>,
    off: Image<'static>,
    on: Image<'static>,
}

/// Tepsi ikonunu ve menüsünü kurar, `Tray` olarak yönetime ekler.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let large = small_icon_size() > 16;
    let (off, on) = if large {
        (Image::from_bytes(OFF_32)?, Image::from_bytes(ON_32)?)
    } else {
        (Image::from_bytes(OFF_16)?, Image::from_bytes(ON_16)?)
    };

    let snap = app.state::<Runner>().status();
    let state = snap.state;
    let (label, enabled) = toggle_item(state, snap.locked);
    let toggle = MenuItem::with_id(app, ITEM_TOGGLE, label, enabled, None::<&str>)?;
    let show = MenuItem::with_id(app, ITEM_SHOW, "Pencereyi göster", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, ITEM_QUIT, "Çıkış", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle, &show, &separator, &quit])?;

    let icon = TrayIconBuilder::with_id(TRAY_ID)
        .icon(if state == State::Running {
            on.clone()
        } else {
            off.clone()
        })
        .tooltip(tooltip(state))
        .menu(&menu)
        // Sol tık pencereyi açar/gizler; menü yalnız sağ tıkta.
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(on_tray_icon_event)
        .build(app)?;

    app.manage(Tray {
        icon,
        toggle,
        off,
        on,
    });
    Ok(())
}

/// Durum değişince ikon, ipucu ve Başlat/Durdur öğesini günceller. Tepsi yoksa bir şey yapmaz.
/// Herhangi bir iş parçacığından çağrılabilir (Tauri çağrıları ana iş parçacığına taşır).
/// `locked`: profil sınağı sürüyor; Başlat/Durdur devre dışı.
pub fn update(app: &AppHandle, state: State, locked: bool) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    let image = if state == State::Running {
        &tray.on
    } else {
        &tray.off
    };
    let _ = tray.icon.set_icon(Some(image.clone()));
    let _ = tray.icon.set_tooltip(Some(tooltip(state)));
    let (label, enabled) = toggle_item(state, locked);
    let _ = tray.toggle.set_text(label);
    let _ = tray.toggle.set_enabled(enabled);
}

/// Tepsi kurulu mu? Değilse pencere kapatma uygulamayı kapatır (yoksa geri getirilemez).
pub fn is_active(app: &AppHandle) -> bool {
    app.try_state::<Tray>().is_some()
}

/// Ana pencereyi gösterir, küçültülmüşse geri yükler ve öne getirir.
pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        // Küçültülürken gizlenen pencere küçültülmüş kalır; show() tek başına geri getirmez.
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn toggle_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return;
    };
    let shown = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if shown {
        let _ = window.hide();
    } else {
        show_main_window(app);
    }
}

fn tooltip(state: State) -> &'static str {
    match state {
        State::Idle => "GoodbyeDPI — Kapalı",
        State::Starting => "GoodbyeDPI — Başlatılıyor…",
        State::Running => "GoodbyeDPI — Etkin",
        State::Stopping => "GoodbyeDPI — Durduruluyor…",
        State::Error => "GoodbyeDPI — Hata",
    }
}

/// Başlat/Durdur öğesinin etiketi ve etkinliği. Geçiş durumlarında ve profil sınağı sürerken
/// devre dışı.
fn toggle_item(state: State, locked: bool) -> (&'static str, bool) {
    if locked {
        return ("Profil sınanıyor…", false);
    }
    match state {
        State::Idle | State::Error => ("Başlat", true),
        State::Running => ("Durdur", true),
        State::Starting | State::Stopping => ("Durdur", false),
    }
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        ITEM_TOGGLE => {
            let runner = app.state::<Runner>();
            let snap = runner.status();
            match snap.state {
                // Arayüzdeki şalterle aynı yol: kayıtlı ayarlardan başlat. Hata (ör. boş site
                // listesi) durum olarak yayılır ve arayüzde görünür.
                State::Idle | State::Error => {
                    crate::start_from_tray(app);
                }
                State::Running => {
                    runner.stop(app, Caller::User);
                }
                State::Starting | State::Stopping => {}
            }
        }
        ITEM_SHOW => show_main_window(app),
        ITEM_QUIT => quit(app),
        _ => {}
    }
}

fn on_tray_icon_event(tray: &TrayIcon<Wry>, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        toggle_main_window(tray.app_handle());
    }
}

/// Gerçek çıkış: önce goodbyedpi.exe temiz durdurulur (Ctrl+C, süre aşılırsa öldürme), sonra
/// uygulama kapanır. `RunEvent::Exit`'teki `shutdown()` ikinci kez çağrılırsa bir şey yapmaz.
pub fn quit(app: &AppHandle) {
    app.state::<Runner>().shutdown();
    app.exit(0);
}

/// Küçük ikon boyutu (SM_CXSMICON): %100 ölçekte 16, daha yüksek ölçeklerde 20/24/32.
fn small_icon_size() -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    unsafe { GetSystemMetrics(SM_CXSMICON) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [State; 5] = [
        State::Idle,
        State::Starting,
        State::Running,
        State::Stopping,
        State::Error,
    ];

    #[test]
    fn embedded_icons_decode_at_expected_sizes() {
        for (bytes, size) in [(OFF_16, 16), (ON_16, 16), (OFF_32, 32), (ON_32, 32)] {
            let image = Image::from_bytes(bytes).expect("png");
            assert_eq!((image.width(), image.height()), (size, size));
        }
    }

    #[test]
    fn tooltips_are_prefixed_and_distinct() {
        let tips: Vec<_> = ALL.iter().map(|&s| tooltip(s)).collect();
        for t in &tips {
            assert!(t.starts_with("GoodbyeDPI — "), "{t}");
        }
        let mut unique = tips.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), tips.len());
    }

    #[test]
    fn toggle_disabled_only_while_transitioning() {
        assert_eq!(toggle_item(State::Idle, false), ("Başlat", true));
        assert_eq!(toggle_item(State::Error, false), ("Başlat", true));
        assert_eq!(toggle_item(State::Running, false), ("Durdur", true));
        assert!(!toggle_item(State::Starting, false).1);
        assert!(!toggle_item(State::Stopping, false).1);
    }

    #[test]
    fn toggle_disabled_while_probing() {
        for s in ALL {
            assert!(!toggle_item(s, true).1);
        }
    }
}
