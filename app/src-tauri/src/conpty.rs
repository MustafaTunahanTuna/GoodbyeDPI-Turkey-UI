//! Alt süreci Windows Pseudo Console (ConPTY) altında başlatma ve çıktısını satır satır okuma.
//!
//! Neden ConPTY: goodbyedpi.exe stdout'u hiç flush etmez. stdout bir pipe olduğunda C çalışma
//! zamanı tam tamponlama yapar; "Filter activated" ya da "Error opening filter" satırları ancak
//! süreç çıkınca gelir (öldürülürse hiç gelmez). ConPTY altında stdout gerçek bir konsol
//! tutamağıdır; CRT tamponlamaz ve satırlar anında akar. ConPTY çıktısı bir terminal akışıdır
//! (VT/ANSI kaçış dizileri içerir); [`VtLines`] bunları ayıklayıp düz satırlar üretir.
//!
//! Pencere: ConPTY'nin konsol ana süreci (conhost) başsız çalışır; görünür pencere açılmaz.
//! CREATE_NO_WINDOW kullanılmaz (ConPTY ile birlikte süreç sözde konsola bağlanmayabilir);
//! yalnız EXTENDED_STARTUPINFO_PRESENT.
//!
//! Temizlik: alt süreç CREATE_SUSPENDED başlatılır, Job Object'e atanır, sonra devam ettirilir.
//! conhost bu uygulamanın çocuğudur, job'da değildir; [`PtyChild`] düşürülünce
//! ClosePseudoConsole ile kapanır. Uygulama çökerse işletim sistemi sinyal pipe'ını kapatır ve
//! conhost kendiliğinden çıkar; alt süreci ise KILL_ON_JOB_CLOSE job sonlandırır.

use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, SetConsoleCtrlHandler, COORD, HPCON,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::winapi::Job;

/// Sözde konsol boyutu. Geniş tutulur ki uzun satırlar kaydırılıp bölünmesin.
const COLS: i16 = 250;
const ROWS: i16 = 50;
/// TerminateProcess ile öldürülen sürecin çıkış kodu.
const KILLED_EXIT_CODE: u32 = 1;

/// Kapanınca CloseHandle çağıran ham tutamak.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    /// Sahipliği bırakır (ör. `File`'a devretmek için).
    fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((OwnedHandle(read), OwnedHandle(write)))
}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Windows komut satırı kurallarına (CommandLineToArgvW / MSVCRT) göre tek argümanı tırnaklar.
fn push_arg(out: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
            continue;
        }
        if c == '"' {
            out.extend(std::iter::repeat('\\').take(backslashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat('\\').take(backslashes));
        }
        out.push(c);
        backslashes = 0;
    }
    out.extend(std::iter::repeat('\\').take(backslashes * 2));
    out.push('"');
}

fn command_line(exe: &Path, args: &[&str]) -> String {
    let mut line = format!("\"{}\"", exe.display());
    for a in args {
        line.push(' ');
        push_arg(&mut line, a);
    }
    line
}

/// ConPTY altında çalışan bir alt süreç. Düşürülünce sözde konsol kapanır ve
/// (hâlâ çalışıyorsa) alt süreç de sonlanır.
pub struct PtyChild {
    process: OwnedHandle,
    pid: u32,
    hpc: HPCON,
    input: Option<File>,
}

// Ham tutamaklar iş parçacıkları arasında güvenle kullanılabilir; erişim Runner'ın
// Mutex'i ile sıralanır.
unsafe impl Send for PtyChild {}

impl PtyChild {
    #[allow(dead_code)] // Testlerde ve örnekte kullanılır.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[allow(dead_code)] // Testlerde kullanılır.
    pub fn raw_process(&self) -> HANDLE {
        self.process.0
    }

    /// Süreç bittiyse çıkış kodunu döndürür; bitmediyse `None`.
    pub fn try_wait(&self) -> io::Result<Option<u32>> {
        self.wait_timeout(Duration::ZERO)
    }

    pub fn wait_timeout(&self, timeout: Duration) -> io::Result<Option<u32>> {
        let ms = timeout.as_millis().min(u32::MAX as u128 - 1) as u32;
        if unsafe { WaitForSingleObject(self.process.0, ms) } != WAIT_OBJECT_0 {
            return Ok(None);
        }
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(code))
    }

    /// Süreci hemen sonlandırır. Zaten bitmişse hata sayılmaz.
    pub fn kill(&self) -> io::Result<()> {
        if unsafe { TerminateProcess(self.process.0, KILLED_EXIT_CODE) } == 0 {
            let err = io::Error::last_os_error();
            if self.try_wait()?.is_none() {
                return Err(err);
            }
        }
        Ok(())
    }

    /// Sözde konsola Ctrl+C (0x03) yazar; conhost bunu CTRL_C_EVENT'e çevirir.
    pub fn interrupt(&mut self) -> io::Result<()> {
        match self.input.as_mut() {
            Some(input) => {
                input.write_all(&[0x03])?;
                input.flush()
            }
            None => Err(io::Error::new(io::ErrorKind::NotConnected, "konsol kapalı")),
        }
    }

    /// Önce Ctrl+C ile temiz kapanış dener; `grace` içinde çıkmazsa öldürür.
    pub fn stop_gracefully(&mut self, grace: Duration) {
        if self.try_wait().ok().flatten().is_some() {
            return;
        }
        if self.interrupt().is_ok() && self.wait_timeout(grace).ok().flatten().is_some() {
            return;
        }
        let _ = self.kill();
        let _ = self.wait_timeout(Duration::from_secs(5));
    }

    /// Sözde konsolu kapatır (idempotent). conhost çıkar, okuma iş parçacığı EOF alır.
    pub fn close_console(&mut self) {
        self.input = None;
        if self.hpc != 0 {
            unsafe { ClosePseudoConsole(self.hpc) };
            self.hpc = 0;
        }
    }
}

impl Drop for PtyChild {
    fn drop(&mut self) {
        self.close_console();
    }
}

/// `exe`'yi `args` ile, `cwd` çalışma dizininde ConPTY altında başlatır ve `job`'a atar.
/// Dönen kanal, VT dizileri ayıklanmış çıktı satırlarını gerçek zamanlı taşır; sözde konsol
/// kapanınca (bkz. [`PtyChild::close_console`]) kanal kapanır.
pub fn spawn(
    exe: &Path,
    args: &[&str],
    cwd: &Path,
    job: &Job,
) -> io::Result<(PtyChild, Receiver<String>)> {
    let (in_read, in_write) = pipe()?;
    let (out_read, out_write) = pipe()?;

    let mut hpc: HPCON = 0;
    let hr = unsafe {
        CreatePseudoConsole(
            COORD { X: COLS, Y: ROWS },
            in_read.0,
            out_write.0,
            0,
            &mut hpc,
        )
    };
    if hr < 0 {
        // HRESULT_FROM_WIN32 ise Win32 kodunu çıkar.
        let code = if (hr as u32) & 0xFFFF_0000 == 0x8007_0000 {
            hr & 0xFFFF
        } else {
            hr
        };
        return Err(io::Error::from_raw_os_error(code));
    }
    // Buradan sonra her çıkış yolunda sözde konsol PtyChild düşürülünce kapanır.
    let mut child = PtyChild {
        process: OwnedHandle(null_mut()),
        pid: 0,
        hpc,
        input: Some(unsafe { File::from_raw_handle(in_write.into_raw()) }),
    };

    // Çıktı daima boşaltılmalı: aksi hâlde eski Windows sürümlerinde ClosePseudoConsole
    // conhost'un yazma çağrısında takılı kalıp bloklayabilir. Bu yüzden okuyucu hemen başlar.
    let (tx, rx) = mpsc::channel::<String>();
    let reader = unsafe { File::from_raw_handle(out_read.into_raw()) };
    thread::spawn(move || read_lines(reader, tx));

    let attr = AttributeList::with_pseudoconsole(hpc)?;
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // Üst sürecin (ör. konsoldan başlatılmış testlerde yönlendirilmiş) std tutamakları
    // miras alınmasın; alt süreç std tutamaklarını sözde konsoldan alır.
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = null_mut();
    si.StartupInfo.hStdOutput = null_mut();
    si.StartupInfo.hStdError = null_mut();
    si.lpAttributeList = attr.as_ptr();

    allow_ctrl_c_in_children();

    let app = wide(exe.as_os_str());
    let mut cmd: Vec<u16> = command_line(exe, args)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dir = wide(cwd.as_os_str());
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
            null(),
            if cwd.as_os_str().is_empty() {
                null()
            } else {
                dir.as_ptr()
            },
            &si.StartupInfo,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(attr);
    // conhost kendi kopyalarını tutar; bizdeki uçlar artık gereksiz.
    drop(in_read);
    drop(out_write);

    let thread = OwnedHandle(pi.hThread);
    child.process = OwnedHandle(pi.hProcess);
    child.pid = pi.dwProcessId;

    if !job.assign_handle(pi.hProcess) {
        let err = io::Error::last_os_error();
        let _ = child.kill();
        return Err(io::Error::new(
            err.kind(),
            format!("alt süreç Job Object'e bağlanamadı: {err}"),
        ));
    }
    if unsafe { ResumeThread(thread.0) } == u32::MAX {
        let err = io::Error::last_os_error();
        let _ = child.kill();
        return Err(err);
    }
    Ok((child, rx))
}

/// Bu sürecin "Ctrl+C'yi yok say" bayrağını temizler; alt süreçler bayrağı buradan devralır.
///
/// Windows bu bayrağı süreç parametrelerinde (`ConsoleFlags`) tutar ve her alt sürece kopyalar.
/// `CREATE_NEW_PROCESS_GROUP` ile başlatılmış ya da `SetConsoleCtrlHandler(NULL, TRUE)` çağırmış
/// bir atadan (ör. bazı kabuklar, IDE'ler, başlatıcılar) gelen bayrak tüm soya iner. Bayrak
/// alt süreçte açıksa conhost'un ürettiği CTRL_C_EVENT sessizce yok sayılır: sözde konsola
/// 0x03 yazmak goodbyedpi.exe'yi durdurmaz ve durdurma her seferinde `STOP_GRACE` sonrası
/// öldürmeye düşer. Bayrak, `CreateProcessW` anında üst sürecinkinden kopyalandığı için
/// başlatmadan hemen önce temizlenir.
///
/// Bu sürecin kendisi için etkisi yoktur: uygulama GUI alt sistemindedir ve bir konsola bağlı
/// değildir, dolayısıyla ona Ctrl+C ulaşmaz. Konsolsuz süreçte de çağrı yalnız bayrağı yazar.
fn allow_ctrl_c_in_children() {
    // NULL işleyici + FALSE: "normal Ctrl+C işlemeyi geri yükle". Başarısızlık kritik değil
    // (en kötü durumda durdurma, süre aşımı sonrası öldürmeye düşer).
    unsafe { SetConsoleCtrlHandler(None, 0) };
}

/// PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE içeren öznitelik listesi.
struct AttributeList {
    buf: Vec<usize>,
}

impl AttributeList {
    fn with_pseudoconsole(hpc: HPCON) -> io::Result<AttributeList> {
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut list = AttributeList {
            buf: vec![0usize; size.div_ceil(size_of::<usize>())],
        };
        if unsafe { InitializeProcThreadAttributeList(list.as_ptr(), 1, 0, &mut size) } == 0 {
            let err = io::Error::last_os_error();
            list.buf.clear(); // Delete çağrılmasın.
            return Err(err);
        }
        // Değer HPCON'un kendisidir (işaretçisi değil); boyut sizeof(HPCON).
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_ptr(&self) -> *mut c_void {
        self.buf.as_ptr() as *mut c_void
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
        }
    }
}

/// Sözde konsol çıktısını okur, satırlara böler ve kanala gönderir. EOF'ta biter.
fn read_lines(mut reader: File, tx: Sender<String>) {
    let mut parser = VtLines::default();
    let mut buf = [0u8; 4096];
    let mut lines = Vec::new();
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        parser.feed(&buf[..n], &mut lines);
        for line in lines.drain(..) {
            // Alıcı gittiyse de okumaya devam et: conhost'un yazması bloklanmasın.
            let _ = tx.send(line);
        }
    }
    if let Some(line) = parser.finish() {
        let _ = tx.send(line);
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum VtState {
    #[default]
    Ground,
    Escape,
    EscIntermediate,
    Csi,
    /// OSC / DCS / SOS / PM / APC: BEL ya da ESC \ ile biter.
    Str,
    StrEsc,
}

/// VT/ANSI kaçış dizilerini ayıklayıp metni satırlara bölen küçük durum makinesi.
///
/// ConPTY, ekranı bir terminale çizer gibi yazar: satır sonları çoğunlukla `\r\n`, boşluk
/// dizileri `ESC[nC` (imleci ileri al), satır değişimleri bazen `ESC[r;cH` olarak gelir.
#[derive(Default)]
pub struct VtLines {
    state: VtState,
    line: Vec<u8>,
    params: Vec<u8>,
    /// Takip edilen imleç satırı (1 tabanlı, yaklaşık). Satır değiştiren imleç
    /// hareketlerinde mevcut satırı bitirmek için kullanılır.
    row: u32,
}

impl VtLines {
    pub fn feed(&mut self, bytes: &[u8], out: &mut Vec<String>) {
        for &b in bytes {
            match self.state {
                VtState::Ground => match b {
                    0x1B => self.state = VtState::Escape,
                    b'\n' => {
                        self.row = (self.row + 1).min(ROWS as u32);
                        self.emit(out);
                    }
                    b'\t' => self.line.push(b' '),
                    0x00..=0x1F | 0x7F => {} // \r, BEL, BS ve diğer kontrol baytları
                    _ => self.line.push(b),
                },
                VtState::Escape => match b {
                    b'[' => {
                        self.params.clear();
                        self.state = VtState::Csi;
                    }
                    b']' | b'P' | b'X' | b'^' | b'_' => self.state = VtState::Str,
                    0x20..=0x2F => self.state = VtState::EscIntermediate,
                    0x1B => {}
                    _ => self.state = VtState::Ground,
                },
                VtState::EscIntermediate => match b {
                    0x20..=0x2F => {}
                    0x1B => self.state = VtState::Escape,
                    _ => self.state = VtState::Ground,
                },
                VtState::Csi => match b {
                    0x20..=0x3F => self.params.push(b),
                    0x40..=0x7E => {
                        self.state = VtState::Ground;
                        self.csi(b, out);
                    }
                    0x1B => self.state = VtState::Escape,
                    0x18 | 0x1A => self.state = VtState::Ground,
                    _ => {}
                },
                VtState::Str => match b {
                    0x07 => self.state = VtState::Ground,
                    0x1B => self.state = VtState::StrEsc,
                    _ => {}
                },
                VtState::StrEsc => match b {
                    b'\\' => self.state = VtState::Ground,
                    0x1B => {}
                    _ => self.state = VtState::Str,
                },
            }
        }
    }

    /// Akış bittiğinde yarım kalan satırı döndürür.
    pub fn finish(&mut self) -> Option<String> {
        let mut out = Vec::new();
        self.emit(&mut out);
        out.pop()
    }

    fn numbers(&self) -> Vec<u32> {
        let text = String::from_utf8_lossy(&self.params);
        text.trim_start_matches(['?', '>', '<', '='])
            .split(';')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    }

    fn csi(&mut self, fin: u8, out: &mut Vec<String>) {
        let nums = self.numbers();
        let first = nums.first().copied().unwrap_or(0);
        match fin {
            // CUF: imleci ileri al. ConPTY boşluk dizilerini böyle sıkıştırır.
            b'C' => {
                let n = first.clamp(1, COLS as u32) as usize;
                self.line.extend(std::iter::repeat(b' ').take(n));
            }
            // CUP / HVP: mutlak konum; satır değişiyorsa mevcut satırı bitir.
            b'H' | b'f' => self.move_to_row(first.max(1), out),
            // VPA: mutlak satır.
            b'd' => self.move_to_row(first.max(1), out),
            // CUU / CUD / CNL / CPL: göreli satır değişimi.
            b'A' | b'F' => {
                let n = first.max(1);
                let target = self.row.saturating_sub(n).max(1);
                self.move_to_row(target, out);
            }
            b'B' | b'E' => {
                let n = first.max(1);
                self.move_to_row(self.row.saturating_add(n), out);
            }
            // Ekran temizleme: mevcut metni bitir.
            b'J' if first == 2 || first == 3 => self.emit(out),
            _ => {} // SGR (m), EL (K), ECH (X), DEC özel modları (h/l) vb.: metin değil.
        }
    }

    fn move_to_row(&mut self, row: u32, out: &mut Vec<String>) {
        if row != self.row {
            self.emit(out);
            self.row = row;
        }
    }

    fn emit(&mut self, out: &mut Vec<String>) {
        if self.line.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.line).trim_end().to_string();
        self.line.clear();
        if !text.is_empty() {
            out.push(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chunks: &[&[u8]]) -> Vec<String> {
        let mut p = VtLines::default();
        let mut out = Vec::new();
        for c in chunks {
            p.feed(c, &mut out);
        }
        out.extend(p.finish());
        out
    }

    #[test]
    fn vt_strips_sequences_and_splits_lines() {
        let raw: &[u8] = b"\x1b[?9001h\x1b[?1004h\x1b[?25l\x1b[2J\x1b[m\x1b[H\
            \x1b]0;C:\\x\\goodbyedpi.exe\x07\x1b[?25h\
            GoodbyeDPI 0.2.3rc3\r\n\r\nOpening\x1b[1Cfilter\x1b[K\r\n\
            Filter activated, GoodbyeDPI is now running!\r\n";
        assert_eq!(
            parse(&[raw]),
            vec![
                "GoodbyeDPI 0.2.3rc3",
                "Opening filter",
                "Filter activated, GoodbyeDPI is now running!",
            ]
        );
    }

    #[test]
    fn vt_handles_sequences_split_across_reads() {
        let out = parse(&[
            b"Error opening fil",
            b"ter: 5\x1b[",
            b"1CAccess is denied.\x1b",
            b"[K\r",
            b"\n",
        ]);
        assert_eq!(out, vec!["Error opening filter: 5 Access is denied."]);
    }

    #[test]
    fn vt_cursor_row_change_ends_line() {
        let out = parse(&[b"\x1b[1;1Hfirst\x1b[2;1Hsecond\x1b[2;10Hsame-row"]);
        assert_eq!(out, vec!["first", "secondsame-row"]);
    }

    #[test]
    fn command_line_quoting() {
        let mut s = String::new();
        push_arg(&mut s, "--dns-addr");
        s.push(' ');
        push_arg(&mut s, "a b");
        s.push(' ');
        push_arg(&mut s, r#"q"uote\"#);
        s.push(' ');
        push_arg(&mut s, "");
        assert_eq!(s, r#"--dns-addr "a b" "q\"uote\\" """#);
    }

    // ---- Gerçek süreçlerle (yönetici gerektirmeyen) ConPTY testleri ----

    use std::collections::HashSet;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Instant;

    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    use crate::winapi;

    /// Süreç testleri conhost/pencere sayımını bozmasın diye sırayla çalışır.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn system32(exe: &str) -> PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join("System32").join(exe)
    }

    /// Görünür üst düzey pencereye sahip süreçlerin PID'leri.
    fn visible_window_pids() -> HashSet<u32> {
        unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let set = &mut *(lparam as *mut HashSet<u32>);
            if IsWindowVisible(hwnd) != 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, &mut pid);
                set.insert(pid);
            }
            1
        }
        let mut set = HashSet::new();
        unsafe { EnumWindows(Some(cb), &mut set as *mut HashSet<u32> as LPARAM) };
        set
    }

    /// Bu test sürecinin çocuğu olan konsol ana süreçleri (ConPTY'nin conhost'u).
    fn console_hosts() -> HashSet<u32> {
        let me = unsafe { GetCurrentProcessId() };
        winapi::processes()
            .into_iter()
            .filter(|p| {
                p.parent_pid == me
                    && (p.name.eq_ignore_ascii_case("conhost.exe")
                        || p.name.eq_ignore_ascii_case("OpenConsole.exe"))
            })
            .map(|p| p.pid)
            .collect()
    }

    /// `deadline`'a kadar `pred`'i sağlayan satırı bekler; görülen her satırı `log`'a ekler.
    fn wait_line(
        rx: &Receiver<String>,
        deadline: Instant,
        log: &mut Vec<String>,
        pred: impl Fn(&str) -> bool,
    ) -> Option<String> {
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            let line = rx.recv_timeout(left).ok()?;
            log.push(line.clone());
            if pred(&line) {
                return Some(line);
            }
        }
    }

    /// ping her saniye bir yanıt satırı yazar. Satırlar süreç sürerken, ~1 sn arayla
    /// gelmeli; görünür pencere açılmamalı; süreç job'da olmalı; ClosePseudoConsole
    /// sonrası conhost kapanmalı.
    #[test]
    fn conpty_streams_lines_live_without_window() {
        let _s = serial();
        let job = Job::new().expect("job");
        let hosts_before = console_hosts();
        let windows_before = visible_window_pids();

        let t0 = Instant::now();
        let (mut child, rx) = spawn(
            &system32("PING.EXE"),
            &["-n", "4", "127.0.0.1"],
            &system32(""),
            &job,
        )
        .expect("spawn");

        let mut in_job: BOOL = 0;
        unsafe { IsProcessInJob(child.raw_process(), job.raw(), &mut in_job) };
        assert_ne!(in_job, 0, "alt süreç job'da değil");

        let mut log = Vec::new();
        let mut stamps = Vec::new();
        let mut alive_at_first = false;
        let mut new_windows = HashSet::new();
        let mut new_hosts = HashSet::new();
        while stamps.len() < 4 {
            let Some(_) = wait_line(&rx, t0 + Duration::from_secs(15), &mut log, |l| {
                l.contains("TTL=")
            }) else {
                break;
            };
            if stamps.is_empty() {
                alive_at_first = child.try_wait().unwrap().is_none();
                new_hosts = console_hosts().difference(&hosts_before).copied().collect();
                let mut ours = new_hosts.clone();
                ours.insert(child.pid());
                new_windows = visible_window_pids()
                    .difference(&windows_before)
                    .filter(|pid| ours.contains(pid))
                    .copied()
                    .collect();
            }
            stamps.push(t0.elapsed());
        }
        let exit = child.wait_timeout(Duration::from_secs(10)).unwrap();
        println!("ping lines: {log:#?}");
        println!(
            "TTL line times: {stamps:?}; exit: {exit:?}; t={:?}",
            t0.elapsed()
        );
        println!("new console hosts: {new_hosts:?}; new visible windows of ours: {new_windows:?}");

        assert_eq!(stamps.len(), 4, "4 yanıt satırı bekleniyordu: {log:?}");
        assert!(alive_at_first, "ilk satır süreç bitmeden gelmeliydi");
        assert!(
            stamps[0] < Duration::from_millis(1500),
            "ilk satır geç: {stamps:?}"
        );
        assert!(
            stamps[3] - stamps[0] >= Duration::from_millis(2500),
            "satırlar toplu geldi (gerçek zamanlı değil): {stamps:?}"
        );
        assert!(
            new_windows.is_empty(),
            "görünür pencere açıldı: {new_windows:?}"
        );
        assert!(exit.is_some());

        // Sözde konsol kapanınca conhost da kapanmalı ve okuyucu kanalı kapanmalı.
        child.close_console();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !console_hosts().is_disjoint(&new_hosts) {
            thread::sleep(Duration::from_millis(50));
        }
        assert!(
            console_hosts().is_disjoint(&new_hosts),
            "conhost ClosePseudoConsole sonrası kapanmadı"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let closed = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Err(mpsc::RecvTimeoutError::Disconnected) => break true,
                _ if Instant::now() > deadline => break false,
                _ => {}
            }
        };
        assert!(closed, "okuyucu kanalı kapanmadı");
    }

    /// Ctrl+C (0x03) sözde konsol üzerinden alt sürece ulaşmalı ve onu kapatmalı.
    ///
    /// Önce bu süreçte "Ctrl+C'yi yok say" bayrağı açılır: test, bayrağı devralan bir atadan
    /// (ör. CREATE_NEW_PROCESS_GROUP ile açılmış bir kabuk) başlatılmış gibi koşar. Bayrak
    /// alt sürece geçseydi ping Ctrl+C'yi yok sayar ve test zaman aşımına uğrardı;
    /// `spawn` bayrağı temizlediği için geçmeli (bkz. `allow_ctrl_c_in_children`).
    #[test]
    fn conpty_ctrl_c_stops_child() {
        let _s = serial();
        unsafe { SetConsoleCtrlHandler(None, 1) };
        let job = Job::new().expect("job");
        let (mut child, rx) = spawn(
            &system32("PING.EXE"),
            &["-n", "30", "127.0.0.1"],
            &system32(""),
            &job,
        )
        .expect("spawn");
        let mut log = Vec::new();
        let first = wait_line(
            &rx,
            Instant::now() + Duration::from_secs(10),
            &mut log,
            |l| l.contains("TTL="),
        );
        assert!(first.is_some(), "ping çıktısı gelmedi: {log:?}");
        let t = Instant::now();
        child.interrupt().expect("interrupt");
        let exit = child.wait_timeout(Duration::from_millis(1500)).unwrap();
        println!("exit after Ctrl+C: {exit:?} in {:?}", t.elapsed());
        assert!(exit.is_some(), "Ctrl+C sonrası 1.5 sn içinde çıkmadı");
    }

    /// CRT tamponlama kanıtı: Python stdout'u yalnız konsolda (isatty) satır tamponlu.
    /// ConPTY altında ilk satır hemen gelmeli; pipe altında ise ancak süreç bitince gelir.
    /// Python yoksa test atlanır.
    #[test]
    fn conpty_child_sees_a_console_and_is_not_block_buffered() {
        let _s = serial();
        let Some(python) = std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .map(|d| d.join("python.exe"))
                .find(|p| p.is_file() && !p.to_string_lossy().contains("WindowsApps"))
        }) else {
            println!("python.exe yok; test atlandı");
            return;
        };
        let script = "import sys,time; print('tty=%s' % sys.stdout.isatty()); \
                      time.sleep(2); print('end')";

        // ConPTY
        let job = Job::new().expect("job");
        let t0 = Instant::now();
        let (child, rx) =
            spawn(&python, &["-I", "-c", script], &system32(""), &job).expect("spawn");
        let mut log = Vec::new();
        let first = wait_line(&rx, t0 + Duration::from_secs(10), &mut log, |l| {
            l.starts_with("tty=")
        });
        let first_at = t0.elapsed();
        let alive = child.try_wait().unwrap().is_none();
        let _ = wait_line(&rx, t0 + Duration::from_secs(10), &mut log, |l| l == "end");
        println!("conpty: first={first:?} at {first_at:?}, alive={alive}, lines={log:?}");
        assert_eq!(first.as_deref(), Some("tty=True"));
        assert!(alive && first_at < Duration::from_millis(1500));

        // Karşılaştırma: düz pipe (eski yöntem). Satır ancak süreç çıkınca gelir.
        let t0 = Instant::now();
        let mut piped = std::process::Command::new(&python)
            .args(["-I", "-c", script])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python");
        let mut text = String::new();
        let mut so = piped.stdout.take().unwrap();
        let mut b = [0u8; 64];
        let n = so.read(&mut b).unwrap();
        let first_pipe_at = t0.elapsed();
        text.push_str(&String::from_utf8_lossy(&b[..n]));
        let _ = so.read_to_string(&mut text);
        let _ = piped.wait();
        println!("pipe: first bytes at {first_pipe_at:?}: {text:?}");
        assert!(text.starts_with("tty=False"));
        assert!(
            first_pipe_at >= Duration::from_millis(1800),
            "pipe beklenmedik şekilde akıyor"
        );
    }
}
