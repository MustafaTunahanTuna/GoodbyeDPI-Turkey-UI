//! Profil sınağı: hangi profilin verilen adresi açtığını ölçer.
//!
//! Sıra: çalışan GoodbyeDPI durdurulur → GoodbyeDPI kapalıyken bir kez denenir (referans: engel
//! var mı?) → her farklı profil komutu için: kayıtlı DNS/QUIC ayarlarıyla başlat, "Filter
//! activated" bekle, `https://<adres>/` iste (bkz. `http.rs`), süreyi ölç, durdur. Site listesi
//! sınama sırasında kullanılmaz (her profil listesiz denenir).
//!
//! DNS yönlendirmesi profilden ayrı olduğu için bazı profiller aynı komutu üretir (Alternatif 1 ile
//! 3, 2 ile 4, 5 ile 6). Aynı komut iki kez denenmez; satır, aynı komutu veren profilleri de
//! listeler.
//!
//! Sınak sürerken runner kilitlidir: arayüz şalteri ve tepsideki Başlat/Durdur çalışmaz. Bitince
//! (iptal dahil) kilit açılır; önceden çalışıyorduysa kayıtlı ayarlarla yeniden başlatılır.
//! İlerleme `gdpi://probe` olayıyla tam rapor olarak yayılır.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::http::{self, Outcome};
use crate::runner::{Caller, Runner, State};
use crate::settings::{self, Settings, PROFILES};

pub const EVENT: &str = "gdpi://probe";
const REFERENCE_ID: &str = "off";
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
/// "Filter activated" için azami bekleme (normalde 1-2 sn).
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum RowStatus {
    Pending,
    Active,
    Ok,
    Fail,
    Skipped,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    /// Profil kimliği ya da referans satırı için "off".
    pub id: String,
    pub name: String,
    /// Aynı komutu üreten diğer profillerin adları.
    pub same_as: Vec<String>,
    /// Mod/TTL argümanları (referans için boş).
    pub args: String,
    pub status: RowStatus,
    pub ms: Option<u64>,
    pub detail: Option<String>,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub address: String,
    pub running: bool,
    pub cancelled: bool,
    pub rows: Vec<Row>,
    /// En hızlı başarılı profil (referans hariç).
    pub recommended: Option<String>,
    /// Sınağı yarıda kesen hata (ör. GoodbyeDPI hiç başlatılamadı).
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Probe {
    report: Mutex<Option<Report>>,
    cancel: AtomicBool,
    active: AtomicBool,
}

impl Probe {
    pub fn report(&self) -> Option<Report> {
        self.report
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn set(&self, app: &AppHandle, report: &Report) {
        *self.report.lock().unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
        let _ = app.emit(EVENT, report);
    }
}

/// Kullanıcının yazdığı adresi ana bilgisayar adına indirger: şema, yol, port ve sondaki nokta
/// atılır, küçük harfe çevrilir, alan adı kuralına göre doğrulanır.
pub fn normalize_address(input: &str) -> Result<String, String> {
    let mut s = input.trim().to_lowercase();
    for scheme in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            s = rest.to_string();
        }
    }
    if let Some(i) = s.find(['/', '?', '#']) {
        s.truncate(i);
    }
    if let Some(i) = s.find(':') {
        s.truncate(i);
    }
    let s = s.trim_end_matches('.').to_string();
    if s.is_empty() {
        return Err("Sınanacak bir adres yazın (ör. discord.com).".into());
    }
    settings::validate_domain(&s).map_err(|e| format!("Adres geçersiz: {e}"))?;
    Ok(s)
}

/// Farklı komut üreten profil grupları (sıra PROFILES ile aynı; ilk profil grubun temsilcisi).
fn groups() -> Vec<Vec<&'static settings::Profile>> {
    let mut groups: Vec<Vec<&'static settings::Profile>> = Vec::new();
    for p in PROFILES {
        match groups
            .iter_mut()
            .find(|g| g[0].mode == p.mode && g[0].ttl == p.ttl)
        {
            Some(g) => g.push(p),
            None => groups.push(vec![p]),
        }
    }
    groups
}

fn initial_rows() -> Vec<Row> {
    let mut rows = vec![Row {
        id: REFERENCE_ID.into(),
        name: "GoodbyeDPI kapalı".into(),
        same_as: vec![],
        args: String::new(),
        status: RowStatus::Pending,
        ms: None,
        detail: None,
    }];
    for g in groups() {
        rows.push(Row {
            id: g[0].id.into(),
            name: g[0].name.into(),
            same_as: g[1..].iter().map(|p| p.name.to_string()).collect(),
            args: g[0].core_args().join(" "),
            status: RowStatus::Pending,
            ms: None,
            detail: None,
        });
    }
    rows
}

/// En hızlı başarılı profil satırı (referans hariç).
pub fn recommend(rows: &[Row]) -> Option<String> {
    rows.iter()
        .filter(|r| r.id != REFERENCE_ID && r.status == RowStatus::Ok)
        .min_by_key(|r| r.ms.unwrap_or(u64::MAX))
        .map(|r| r.id.clone())
}

/// Sınağı arka planda başlatır. Zaten sürüyorsa hata.
pub fn start(app: &AppHandle, address: &str, settings: Settings) -> Result<Report, String> {
    let address = normalize_address(address)?;
    let probe = app.state::<Arc<Probe>>().inner().clone();
    if probe.active.swap(true, Ordering::SeqCst) {
        return Err("Profil sınağı zaten sürüyor.".into());
    }
    probe.cancel.store(false, Ordering::SeqCst);
    let report = Report {
        address: address.clone(),
        running: true,
        cancelled: false,
        rows: initial_rows(),
        recommended: None,
        error: None,
    };
    probe.set(app, &report);

    let runner = app.state::<Runner>().inner().clone();
    // Kilidi hemen al: komut döndükten sonra kullanıcı şalteri araya giremesin.
    runner.set_locked(app, true);
    let thread_app = app.clone();
    let initial = report.clone();
    thread::spawn(move || {
        run(&thread_app, &probe, &runner, report, settings);
        probe.active.store(false, Ordering::SeqCst);
    });
    Ok(initial)
}

fn is_busy(state: State) -> bool {
    matches!(state, State::Starting | State::Running | State::Stopping)
}

/// Çalışıyorsa durdurur ve Idle'a döner (Error de temizlenir).
fn stop_and_wait(app: &AppHandle, runner: &Runner) {
    runner.stop(app, Caller::Probe);
    let snap = runner.wait_for(STOP_TIMEOUT, None, |s| !is_busy(s));
    if snap.state == State::Error {
        runner.stop(app, Caller::Probe);
    }
}

fn run(app: &AppHandle, probe: &Probe, runner: &Runner, mut report: Report, settings: Settings) {
    let cancel = &probe.cancel;
    let was_running = matches!(runner.status().state, State::Starting | State::Running);
    stop_and_wait(app, runner);

    let group_profiles = groups();
    for index in 0..report.rows.len() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        report.rows[index].status = RowStatus::Active;
        probe.set(app, &report);

        let result = if index == 0 {
            measure(&report.address, cancel)
        } else {
            let profile = group_profiles[index - 1][0];
            attempt(app, runner, &settings, profile, &report.address, cancel)
        };

        let row = &mut report.rows[index];
        match result {
            Step::Done(Outcome::Ok { status, ms }) => {
                row.status = RowStatus::Ok;
                row.ms = Some(ms);
                row.detail = Some(format!("HTTP {status}"));
            }
            Step::Done(Outcome::Fail { reason, ms }) => {
                row.status = RowStatus::Fail;
                row.ms = Some(ms);
                row.detail = Some(reason);
            }
            Step::Done(Outcome::Cancelled) => {
                row.status = RowStatus::Skipped;
            }
            Step::StartFailed(message) => {
                row.status = RowStatus::Fail;
                row.detail = Some("GoodbyeDPI başlatılamadı".into());
                report.error = Some(message);
                probe.set(app, &report);
                break;
            }
        }
        probe.set(app, &report);
    }

    let cancelled = cancel.load(Ordering::SeqCst);
    for row in report.rows.iter_mut() {
        if matches!(row.status, RowStatus::Pending | RowStatus::Active) {
            row.status = RowStatus::Skipped;
        }
    }
    report.cancelled = cancelled;
    report.recommended = recommend(&report.rows);

    // Önceki durumu geri yükle: kilidi aç, önceden çalışıyorduysa kayıtlı ayarlarla başlat.
    stop_and_wait(app, runner);
    runner.set_locked(app, false);
    if was_running {
        let _ = crate::start_configured(app, Caller::User);
    }
    report.running = false;
    probe.set(app, &report);
}

enum Step {
    Done(Outcome),
    /// GoodbyeDPI hiç başlamadı (ör. sürücü hatası, başka kopya); sınak sürdürülmez.
    StartFailed(String),
}

fn attempt(
    app: &AppHandle,
    runner: &Runner,
    settings: &Settings,
    profile: &'static settings::Profile,
    address: &str,
    cancel: &AtomicBool,
) -> Step {
    // Site listesi yok (blacklist yolu verilmez); DNS ve QUIC kayıtlı ayarlardan.
    let launch = match settings.launch_with(profile, None) {
        Ok(l) => l,
        Err(e) => return Step::StartFailed(e),
    };
    if let Err(e) = runner.start(app, launch, Caller::Probe) {
        return Step::StartFailed(e);
    }
    let snap = runner.wait_for(READY_TIMEOUT, Some(cancel), |s| s != State::Starting);
    let step = match snap.state {
        State::Running => measure(address, cancel),
        State::Starting if cancel.load(Ordering::SeqCst) => Step::Done(Outcome::Cancelled),
        State::Starting => Step::StartFailed(
            "GoodbyeDPI belirlenen sürede hazır olmadı (\"Filter activated\" satırı gelmedi)."
                .into(),
        ),
        _ => Step::StartFailed(
            snap.message
                .unwrap_or_else(|| "GoodbyeDPI beklenmedik şekilde kapandı.".into()),
        ),
    };
    stop_and_wait(app, runner);
    step
}

fn measure(address: &str, cancel: &AtomicBool) -> Step {
    flush_dns_cache();
    Step::Done(http::https_get(address, HTTP_TIMEOUT, cancel))
}

/// Önceki denemeden önbelleğe alınmış (ör. ISS'nin zehirlediği) DNS yanıtları sonraki denemeyi
/// etkilemesin. goodbyedpi `--dns-addr` ile zaten temizler; DNS kapalıyken de temizlensin.
fn flush_dns_cache() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("ipconfig.exe")
        .arg("/flushdns")
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_normalization() {
        assert_eq!(normalize_address(" Discord.com ").unwrap(), "discord.com");
        assert_eq!(
            normalize_address("https://discord.com/app?x=1").unwrap(),
            "discord.com"
        );
        assert_eq!(normalize_address("http://a.b.com:443/").unwrap(), "a.b.com");
        assert_eq!(normalize_address("discord.com.").unwrap(), "discord.com");
        assert!(normalize_address("").is_err());
        assert!(normalize_address("discord").is_err());
        assert!(normalize_address("bad_host.com").is_err());
    }

    #[test]
    fn identical_commands_are_grouped() {
        let rows = initial_rows();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "off",
                "default",
                "superonline-1",
                "superonline-2",
                "superonline-5"
            ]
        );
        assert_eq!(rows[2].same_as, vec!["Alternatif 3"]);
        assert_eq!(rows[3].same_as, vec!["Alternatif 4"]);
        assert_eq!(rows[4].same_as, vec!["Alternatif 6"]);
        assert_eq!(rows[1].args, "-5 --set-ttl 5");
        assert_eq!(rows[4].args, "-9");
    }

    #[test]
    fn recommendation_is_fastest_success_excluding_reference() {
        let mut rows = initial_rows();
        rows[0].status = RowStatus::Ok;
        rows[0].ms = Some(10);
        rows[1].status = RowStatus::Ok;
        rows[1].ms = Some(900);
        rows[2].status = RowStatus::Fail;
        rows[2].ms = Some(50);
        rows[3].status = RowStatus::Ok;
        rows[3].ms = Some(300);
        assert_eq!(recommend(&rows).as_deref(), Some("superonline-2"));
        for r in rows.iter_mut().skip(1) {
            r.status = RowStatus::Fail;
        }
        assert_eq!(recommend(&rows), None);
    }
}
