//! goodbyedpi.exe (GoodbyeDPI-Turkey 0.2.3rc3, WinDivert 2.2) sürecinin yaşam döngüsü:
//! başlatma, hazır tespiti, durdurma, olaylar.
//!
//! Çıktı: goodbyedpi.c stdout'u hiç flush etmez; pipe'a bağlıyken CRT tam tamponlar ve satırlar
//! ancak süreç çıkınca gelir. Bu yüzden süreç bir sözde konsol (ConPTY, bkz. `conpty.rs`)
//! altında başlatılır: stdout konsol olduğu için satırlar anında akar. Pencere açılmaz.
//!
//! Hazır tespiti:
//!   1. "Filter activated, GoodbyeDPI is now running!" satırı -> Running (asıl sinyal).
//!   2. Yalnız güvenlik ağı: 25 sn hayatta kalma (die()'ın 20 sn'lik uykusundan uzun) ve hiç
//!      hata satırı görülmemiş olması. Hata satırı görüldüyse asla Running denmez.
//!
//! WinDivert sürücü hizmetinin durumu sinyal olarak KULLANILMAZ (başka kurulumlardan
//! sürekli RUNNING kalabilir; sahte "Etkin" üretir).
//!
//! Hata: "Error opening filter: N ..." satırı görülünce süreç hemen öldürülür (die()'ın 20 sn
//! uykusu beklenmez) ve N koduna göre Türkçe mesaj gösterilir. Başka bir erken çıkışta son
//! çıktı satırları ayrıntı olarak gösterilir.
//!
//! Durdurma: önce sözde konsola Ctrl+C yazılır (goodbyedpi SIGINT'te WinDivert tutamaklarını
//! kapatıp çıkar); `STOP_GRACE` içinde çıkmazsa süreç öldürülür.
//!
//! Kilit: profil sınağı sürerken (`set_locked(true)`) kullanıcıdan gelen başlat/durdur (arayüz
//! şalteri, tepsi) reddedilir; yalnız sınağın kendisi `*_as_probe` çağrılarıyla başlatıp durdurur.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::conpty::{self, PtyChild};
use crate::settings::{Launch, Settings};
use crate::winapi;

const EXE_NAME: &str = "goodbyedpi.exe";
const READY_LINE: &str = "Filter activated, GoodbyeDPI is now running!";
const ERROR_LINE: &str = "Error opening filter:";
const EVENT: &str = "gdpi://state";

/// die() 20 sn uyur; bunun üstünde hayatta kalan ve hata yazmamış süreç hata yolunda değildir.
const SAFETY_NET_AFTER: Duration = Duration::from_secs(25);
/// Ctrl+C sonrası temiz kapanış için tanınan süre; sonra öldürülür.
const STOP_GRACE: Duration = Duration::from_millis(1500);
/// Uygulama kapanırken temiz kapanış için tanınan süre (arayüz iş parçacığını bloklar).
const SHUTDOWN_GRACE: Duration = Duration::from_millis(1000);
const TAIL_LINES: usize = 30;
/// STATUS_DLL_NOT_FOUND
const EXIT_DLL_NOT_FOUND: u32 = 0xC000_0135;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Starting,
    Running,
    Stopping,
    Error,
}

/// Frontend'e giden anlık görüntü (`status()` dönüşü ve `gdpi://state` olayı).
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub state: State,
    pub message: Option<String>,
    pub detail: Option<String>,
    /// Unix epoch, milisaniye; yalnızca `running` iken dolu.
    pub started_at: Option<u64>,
    /// Son başlatmanın (ya da henüz başlatılmadıysa varsayılan ayarların) profili.
    pub profile: String,
    pub profile_name: String,
    /// DNS özeti; `None` = yönlendirme yok.
    pub dns: Option<String>,
    /// DNS argümanları çıkarılmış mod özeti.
    pub mode: String,
    /// Tam argüman satırı.
    pub args: String,
    /// Profil sınağı sürüyor; kullanıcı başlat/durdur kilitli.
    pub locked: bool,
}

struct Inner {
    state: State,
    message: Option<String>,
    detail: Option<String>,
    started_at: Option<u64>,
    launch: Launch,
    child: Option<PtyChild>,
    /// Kullanıcının durdurma istediği an (Ctrl+C gönderildi); süre aşılırsa öldürülür.
    stop_requested: Option<Instant>,
    generation: u64,
}

impl Inner {
    fn snapshot(&self, locked: bool) -> Snapshot {
        Snapshot {
            state: self.state,
            message: self.message.clone(),
            detail: self.detail.clone(),
            started_at: self.started_at,
            profile: self.launch.profile_id.clone(),
            profile_name: self.launch.profile_name.clone(),
            dns: self.launch.dns_label.clone(),
            mode: self.launch.mode_label.clone(),
            args: self.launch.command_line(),
            locked,
        }
    }
}

struct Shared {
    inner: Mutex<Inner>,
    job: Option<winapi::Job>,
    locked: AtomicBool,
    /// Uygulama kapanıyor: yeni başlatma yok.
    closed: AtomicBool,
}

/// Başlat/durdur isteğinin kaynağı: kullanıcı (arayüz/tepsi) kilide takılır, sınak takılmaz.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    User,
    Probe,
}

pub const LOCKED_MESSAGE: &str =
    "Profil sınağı sürüyor; bitince ya da iptal edilince yeniden deneyin.";

#[derive(Clone)]
pub struct Runner(Arc<Shared>);

impl Runner {
    pub fn new() -> Runner {
        let launch = Settings::default()
            .launch(None)
            .expect("varsayılan ayarlar geçerli olmalı");
        Runner(Arc::new(Shared {
            inner: Mutex::new(Inner {
                state: State::Idle,
                message: None,
                detail: None,
                started_at: None,
                launch,
                child: None,
                stop_requested: None,
                generation: 0,
            }),
            job: winapi::Job::new(),
            locked: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn is_locked(&self) -> bool {
        self.0.locked.load(Ordering::SeqCst)
    }

    fn snap(&self, g: &Inner) -> Snapshot {
        g.snapshot(self.is_locked())
    }

    pub fn status(&self) -> Snapshot {
        let g = self.lock();
        self.snap(&g)
    }

    /// Çalışan (ya da başlamakta olan) sürecin başlatma planı.
    pub fn active_launch(&self) -> Option<Launch> {
        let g = self.lock();
        matches!(g.state, State::Starting | State::Running).then(|| g.launch.clone())
    }

    /// Sınak kilidini açar/kapatır ve durumu yayar.
    pub fn set_locked(&self, app: &AppHandle, locked: bool) {
        self.0.locked.store(locked, Ordering::SeqCst);
        let snap = self.status();
        Self::publish(app, &snap);
    }

    /// Durumu yayar: arayüze `gdpi://state` olayı, tepsiye ikon/ipucu/menü güncellemesi.
    /// Kilit tutulurken çağrılmamalı (tepsi güncellemesi ana iş parçacığını bekleyebilir).
    fn publish(app: &AppHandle, snap: &Snapshot) {
        let _ = app.emit(EVENT, snap);
        crate::tray::update(app, snap.state, snap.locked);
    }

    pub fn start(
        &self,
        app: &AppHandle,
        launch: Launch,
        caller: Caller,
    ) -> Result<Snapshot, String> {
        if caller == Caller::User && self.is_locked() {
            return Err(LOCKED_MESSAGE.into());
        }
        if self.0.closed.load(Ordering::SeqCst) {
            return Err("Uygulama kapanıyor.".into());
        }
        let snap = {
            let mut g = self.lock();
            if matches!(g.state, State::Starting | State::Running | State::Stopping) {
                return Err("GoodbyeDPI zaten çalışıyor ya da durum değişiyor.".into());
            }
            g.launch = launch;
            g.started_at = None;
            g.detail = None;
            g.stop_requested = None;

            match self.spawn(app, &mut g) {
                Ok(rx) => {
                    g.generation += 1;
                    g.state = State::Starting;
                    g.message = None;
                    let generation = g.generation;
                    let snap = self.snap(&g);
                    let runner = self.clone();
                    let app = app.clone();
                    thread::spawn(move || runner.monitor(app, generation, rx));
                    snap
                }
                Err(message) => {
                    g.state = State::Error;
                    g.message = Some(message);
                    self.snap(&g)
                }
            }
        };
        Self::publish(app, &snap);
        Ok(snap)
    }

    /// Süreci sözde konsol altında başlatır ve Job Object'e atar. Kilit tutulurken
    /// çağrılır; hızlıdır.
    fn spawn(&self, app: &AppHandle, g: &mut Inner) -> Result<Receiver<String>, String> {
        if let Some(pid) = winapi::find_process(EXE_NAME) {
            return Err(format!(
                "Başka bir {EXE_NAME} zaten çalışıyor (PID {pid}). Önce onu kapatın; \
                 aynı anda iki kopya çalıştırılamaz."
            ));
        }
        let exe = resolve_exe(app)?;
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        let job = self.0.job.as_ref().ok_or_else(|| {
            "Job Object oluşturulamadı; güvenli başlatma iptal edildi.".to_string()
        })?;

        let args: Vec<&str> = g.launch.args.iter().map(String::as_str).collect();
        let (child, rx) = conpty::spawn(&exe, &args, &dir, job)
            .map_err(|e| format!("{EXE_NAME} başlatılamadı: {e}"))?;
        g.child = Some(child);
        Ok(rx)
    }

    /// Durdurur (ya da hata durumunu temizler). Kullanıcı isteği sınak sürerken yok sayılır.
    pub fn stop(&self, app: &AppHandle, caller: Caller) -> Snapshot {
        if caller == Caller::User && self.is_locked() {
            return self.status();
        }
        let snap = {
            let mut g = self.lock();
            match g.state {
                State::Idle | State::Stopping => return self.snap(&g),
                State::Error => {
                    // Hata kutusunu kapatma: temiz başlangıca dön.
                    g.state = State::Idle;
                    g.message = None;
                    g.detail = None;
                }
                State::Starting | State::Running => {
                    g.state = State::Stopping;
                    g.message = None;
                    g.detail = None;
                    g.started_at = None;
                    g.stop_requested = Some(Instant::now());
                    if let Some(child) = g.child.as_mut() {
                        // Temiz kapanış: Ctrl+C. Yazılamazsa izleyici hemen öldürür.
                        if child.interrupt().is_err() {
                            let _ = child.kill();
                        }
                    }
                }
            }
            self.snap(&g)
        };
        Self::publish(app, &snap);
        snap
    }

    /// Süreç hâlâ tutuluyorsa hemen öldürür (durum geçişini izleyici yapar). Süreç yoksa etkisiz.
    pub fn force_kill(&self) {
        let g = self.lock();
        if let Some(child) = g.child.as_ref() {
            let _ = child.kill();
        }
    }

    /// Süreç başlatılmadan önce oluşan bir hatayı (ör. geçersiz ayar) hata durumu olarak yayar.
    /// Yalnız Idle/Error iken; çalışan süreci etkilemez.
    pub fn fail(&self, app: &AppHandle, message: String) {
        let snap = {
            let mut g = self.lock();
            if !matches!(g.state, State::Idle | State::Error) {
                return;
            }
            g.state = State::Error;
            g.message = Some(message);
            g.detail = None;
            self.snap(&g)
        };
        Self::publish(app, &snap);
    }

    /// Durum `done` koşulunu sağlayana, süre dolana ya da `cancel` kurulana kadar bekler
    /// (100 ms yoklama). Son anlık görüntüyü döndürür.
    pub fn wait_for(
        &self,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
        done: impl Fn(State) -> bool,
    ) -> Snapshot {
        let until = Instant::now() + timeout;
        loop {
            let snap = self.status();
            if done(snap.state)
                || Instant::now() >= until
                || cancel.is_some_and(|c| c.load(Ordering::SeqCst))
            {
                return snap;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    /// Uygulama çıkarken senkron durdur. Job Object zaten yedek güvence.
    pub fn shutdown(&self) {
        let child = {
            let mut g = self.lock();
            self.0.closed.store(true, Ordering::SeqCst);
            g.generation += 1; // izleme iş parçacığını etkisizleştir
            g.state = State::Idle;
            g.started_at = None;
            g.stop_requested = None;
            g.child.take()
        };
        if let Some(mut child) = child {
            child.stop_gracefully(SHUTDOWN_GRACE);
            // Düşürülünce sözde konsol (conhost) da kapanır.
        }
    }

    fn monitor(&self, app: AppHandle, generation: u64, rx: Receiver<String>) {
        let begun = Instant::now();
        let mut out = Output::default();
        let mut killed = false;

        loop {
            // Satır gelince hemen uyan; gelmezse 100 ms'de bir süreç durumuna bak.
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => out.absorb(line),
                Err(RecvTimeoutError::Timeout) => {}
                // Okuyucu bitti (beklenmez): sıkı döngüye girmemek için bekle.
                Err(RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(100)),
            }
            while let Ok(line) = rx.try_recv() {
                out.absorb(line);
            }

            let mut g = self.lock();
            if g.generation != generation {
                return;
            }
            let exit = match g.child.as_ref() {
                Some(child) => child.try_wait(),
                None => return,
            };

            match exit {
                Ok(None) => {}
                Ok(Some(code)) => {
                    // Çıkış bu an itibarıyla kullanıcı durdurmasının sonucu mu? Sonradan gelen
                    // bir stop() (aşağıdaki boşaltma sırasında) hatayı yutmamalı.
                    let was_stopping = g.state == State::Stopping;
                    let child = g.child.take();
                    drop(g);
                    // Kalan çıktıyı topla, sonra sözde konsolu kapat (okuyucu EOF alır).
                    drain(
                        &rx,
                        &mut out,
                        Duration::from_millis(300),
                        Duration::from_millis(1500),
                    );
                    drop(child);
                    drain(
                        &rx,
                        &mut out,
                        Duration::from_millis(300),
                        Duration::from_millis(1000),
                    );

                    let mut g = self.lock();
                    if g.generation != generation {
                        return;
                    }
                    g.started_at = None;
                    g.stop_requested = None;
                    if was_stopping && !out.failed() {
                        g.state = State::Idle;
                        g.message = None;
                        g.detail = None;
                    } else {
                        let (message, detail) = out.describe_exit(code);
                        g.state = State::Error;
                        g.message = Some(message);
                        g.detail = detail;
                    }
                    let snap = self.snap(&g);
                    drop(g);
                    Self::publish(&app, &snap);
                    return;
                }
                Err(e) => {
                    if let Some(child) = g.child.as_ref() {
                        let _ = child.kill();
                    }
                    let child = g.child.take();
                    g.state = State::Error;
                    g.message = Some(format!("Süreç durumu okunamadı: {e}"));
                    g.detail = None;
                    g.started_at = None;
                    g.stop_requested = None;
                    let snap = self.snap(&g);
                    drop(g);
                    drop(child);
                    Self::publish(&app, &snap);
                    return;
                }
            }

            match g.state {
                State::Stopping => {
                    let overdue = g.stop_requested.map_or(true, |t| t.elapsed() >= STOP_GRACE);
                    if overdue && !killed {
                        killed = true;
                        if let Some(child) = g.child.as_ref() {
                            let _ = child.kill();
                        }
                    }
                }
                State::Starting => {
                    if out.failed() {
                        // WinDivertOpen başarısız; die()'ın 20 sn uykusunu beklemeden bitir.
                        if !killed {
                            killed = true;
                            if let Some(child) = g.child.as_ref() {
                                let _ = child.kill();
                            }
                        }
                        continue;
                    }
                    let ready = out.ready_seen || begun.elapsed() >= SAFETY_NET_AFTER;
                    if ready {
                        g.state = State::Running;
                        g.message = None;
                        g.detail = None;
                        g.started_at = Some(now_ms());
                        let snap = self.snap(&g);
                        drop(g);
                        Self::publish(&app, &snap);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Kanaldaki satırları, `quiet` boyunca yeni satır gelmeyene ya da `max` dolana kadar toplar.
fn drain(rx: &Receiver<String>, out: &mut Output, quiet: Duration, max: Duration) {
    let until = Instant::now() + max;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(quiet.min(left)) {
            Ok(line) => out.absorb(line),
            Err(_) => break,
        }
    }
}

/// Süreç çıktısından çıkarılan bilgiler.
#[derive(Default)]
struct Output {
    tail: VecDeque<String>,
    ready_seen: bool,
    error_code: Option<u32>,
    /// Hata satırı ve ardından gelen açıklama satırları.
    error_lines: Vec<String>,
}

impl Output {
    fn absorb(&mut self, line: String) {
        let line = line.trim().to_string();
        if line.is_empty() {
            return;
        }
        if line.contains(READY_LINE) {
            self.ready_seen = true;
        }
        if let Some(pos) = line.find(ERROR_LINE) {
            let rest = &line[pos + ERROR_LINE.len()..];
            self.error_code = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<i64>().ok())
                .map(|n| n as u32);
            self.error_lines.clear();
            self.error_lines.push(line.clone());
        } else if self.failed() && self.error_lines.len() < 8 {
            self.error_lines.push(line.clone());
        }
        if self.tail.len() == TAIL_LINES {
            self.tail.pop_front();
        }
        self.tail.push_back(line);
    }

    /// "Error opening filter" satırı görüldü mü? Görüldüyse süreç asla "çalışıyor" sayılmaz.
    fn failed(&self) -> bool {
        !self.error_lines.is_empty()
    }

    fn describe_exit(&self, code: u32) -> (String, Option<String>) {
        if self.failed() {
            let message = match self.error_code {
                Some(c) => windivert_message(c)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("WinDivert filtresi açılamadı (hata kodu {c}).")),
                None => "WinDivert filtresi açılamadı.".to_string(),
            };
            return (message, Some(self.error_lines.join("\n")));
        }
        if code == EXIT_DLL_NOT_FOUND {
            return (
                "Gerekli DLL (WinDivert.dll) bulunamadı. Uygulama dosyaları eksik; yeniden kurun."
                    .into(),
                None,
            );
        }
        let mut last: Vec<&str> = self.tail.iter().rev().take(6).map(String::as_str).collect();
        last.reverse();
        let detail = if last.is_empty() {
            None
        } else {
            Some(last.join("\n"))
        };
        let code_text = if code >= 0xC000_0000 {
            format!("0x{code:08X}")
        } else {
            code.to_string()
        };
        (
            format!("GoodbyeDPI beklenmedik şekilde kapandı (çıkış kodu {code_text})."),
            detail,
        )
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Kaynak yolu: `resource_dir()/goodbyedpi/x86_64/goodbyedpi.exe`.
/// Debug derlemesinde `resource_dir()` exe klasörüdür (target/debug/goodbyedpi/x86_64);
/// NSIS kurulumunda `$INSTDIR\goodbyedpi\x86_64`. İkisi de `tauri.conf.json` içindeki
/// `bundle.resources` eşlemesinin (`goodbyedpi/x86_64/`) sonucudur.
fn resolve_exe(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .resource_dir()
        .map_err(|e| format!("Kaynak klasörü bulunamadı: {e}"))?;
    let exe = strip_verbatim(&base)
        .join("goodbyedpi")
        .join("x86_64")
        .join(EXE_NAME);
    if exe.is_file() {
        Ok(exe)
    } else {
        Err(format!(
            "{EXE_NAME} bulunamadı. Aranan yer: {}. Uygulama dosyaları eksik; yeniden kurun.",
            exe.display()
        ))
    }
}

/// `\\?\C:\...` önekini kaldırır; sürücü yüklemesi ve çalışma dizini düz yol ister.
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// WinDivert hata kodları. 2, 577, 654, 1275, 1753: src/goodbyedpi.c `init()` içindeki
/// açıklamalara dayanır. 5 (ERROR_ACCESS_DENIED) orada açıklanmaz; yönetici hakkı yokluğudur.
/// WinDivert 2.2 sürücü hizmetinin adı "WinDivert"tir.
fn windivert_message(code: u32) -> Option<&'static str> {
    Some(match code {
        2 => "WinDivert sürücü dosyaları (WinDivert64.sys) bulunamadı. Dosyalar eksik ya da antivirüs tarafından silinmiş olabilir.",
        5 => "Erişim reddedildi. Uygulama yönetici olarak çalışmıyor.",
        577 => "Sürücünün dijital imzası doğrulanamadı. Windows güncellemelerini ve Güvenli Önyükleme ayarını kontrol edin.",
        654 => "Uyumsuz bir WinDivert sürücüsü yüklü (başka bir programdan). O programı kapatın ya da yönetici komut isteminde \"sc stop WinDivert\" ve \"sc delete WinDivert\" komutlarını çalıştırıp yeniden deneyin.",
        1275 => "Sürücü engellendi. Güvenlik yazılımı sürücüyü engelliyor olabilir ya da sanal makine sürücü yüklemeyi desteklemiyor.",
        1753 => "Base Filtering Engine hizmeti kapalı. Windows hizmetlerinden etkinleştirin.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(lines: &[&str]) -> Output {
        let mut out = Output::default();
        for l in lines {
            out.absorb(l.to_string());
        }
        out
    }

    #[test]
    fn ready_line_detected() {
        let out = feed(&[
            "Opening filter",
            "Filter activated, GoodbyeDPI is now running!",
        ]);
        assert!(out.ready_seen);
        assert!(!out.failed());
    }

    #[test]
    fn error_line_parsed_and_mapped() {
        let out = feed(&[
            "Opening filter",
            "Error opening filter: 654 (null)",
            "An incompatible version of the WinDivert driver is currently loaded.",
        ]);
        assert!(out.failed());
        assert_eq!(out.error_code, Some(654));
        let (msg, detail) = out.describe_exit(1);
        assert!(msg.contains("sc delete WinDivert"), "{msg}");
        let detail = detail.unwrap();
        assert!(detail.starts_with("Error opening filter: 654"), "{detail}");
        assert!(detail.contains("incompatible"), "{detail}");
    }

    #[test]
    fn unparsable_error_code_still_counts_as_failure() {
        let out = feed(&["Error opening filter: x"]);
        assert!(out.failed());
        assert_eq!(out.error_code, None);
        assert!(out.describe_exit(1).0.contains("açılamadı"));
    }

    #[test]
    fn early_exit_shows_last_lines() {
        let out = feed(&["GoodbyeDPI 0.2.3rc3", "Set TTL parameter error!"]);
        let (msg, detail) = out.describe_exit(1);
        assert!(msg.contains("çıkış kodu 1"), "{msg}");
        assert!(detail.unwrap().ends_with("Set TTL parameter error!"));
        let (msg, _) = out.describe_exit(0xC000_013A);
        assert!(msg.contains("0xC000013A"), "{msg}");
    }

    #[test]
    fn mapped_codes_match_goodbyedpi_c() {
        for c in [2, 5, 577, 654, 1275, 1753] {
            assert!(windivert_message(c).is_some(), "{c}");
        }
        assert!(windivert_message(87).is_none());
    }
}
