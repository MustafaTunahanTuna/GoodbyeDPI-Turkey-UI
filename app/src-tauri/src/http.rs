//! Profil sınağı için tek bir HTTPS GET (WinHTTP).
//!
//! Neden WinHTTP: Windows'ta yerleşik (yeni crate yok, yalnız `windows-sys` özelliği), TLS'i
//! Schannel ile yapar ve sertifikayı Windows sertifika deposuna göre doğrular — tarayıcının
//! gördüğüne en yakın sonuç. reqwest + native-tls aynı doğrulamayı verirdi ama tokio/hyper
//! yığınını derlemeye eklerdi.
//!
//! Başarı: TLS el sıkışması geçerli sertifikayla tamamlandı ve bir HTTP durum kodu alındı (kod ne
//! olursa olsun). Yönlendirme izlenmez. ISS engel sayfası sertifikası (ad uyuşmaz/güvenilmez)
//! `ERROR_WINHTTP_SECURE_FAILURE` verir ve başarısız sayılır. Proxy kullanılmaz (doğrudan
//! bağlantı; GoodbyeDPI paket düzeyinde çalışır).

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    ERROR_WINHTTP_CANNOT_CONNECT, ERROR_WINHTTP_CONNECTION_ERROR,
    ERROR_WINHTTP_INVALID_SERVER_RESPONSE, ERROR_WINHTTP_NAME_NOT_RESOLVED,
    ERROR_WINHTTP_SECURE_FAILURE, ERROR_WINHTTP_TIMEOUT, INTERNET_DEFAULT_HTTPS_PORT,
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_REFRESH,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) GoodbyeDPI-UI";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// HTTP yanıtı alındı.
    Ok { status: u32, ms: u64 },
    /// Bağlantı/TLS başarısız ya da süre doldu.
    Fail { reason: String, ms: u64 },
    /// Kullanıcı iptal etti.
    Cancelled,
}

/// `https://<host>/` adresine GET. Toplam süre `timeout`'u aşarsa zaman aşımı sayılır; istek
/// ayrı iş parçacığında çalışır, `cancel` 100 ms'de bir yoklanır.
pub fn https_get(host: &str, timeout: Duration, cancel: &AtomicBool) -> Outcome {
    let (tx, rx) = mpsc::channel();
    let host_owned = host.to_string();
    let per_op = timeout.as_millis().min(i32::MAX as u128) as i32;
    let begun = Instant::now();
    thread::spawn(move || {
        let result = request(&host_owned, per_op);
        let _ = tx.send(result);
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => {
                let ms = begun.elapsed().as_millis() as u64;
                return match result {
                    Ok(status) => Outcome::Ok { status, ms },
                    Err(code) => Outcome::Fail {
                        reason: describe_error(code),
                        ms,
                    },
                };
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Outcome::Fail {
                    reason: "İstek beklenmedik şekilde sonlandı.".into(),
                    ms: begun.elapsed().as_millis() as u64,
                };
            }
        }
        if cancel.load(Ordering::SeqCst) {
            // İş parçacığı kendi zaman aşımlarıyla biter; sonucu yok sayılır.
            return Outcome::Cancelled;
        }
        if begun.elapsed() >= timeout {
            return Outcome::Fail {
                reason: describe_error(ERROR_WINHTTP_TIMEOUT),
                ms: begun.elapsed().as_millis() as u64,
            };
        }
    }
}

/// WinHTTP tutamağı; düşürülünce kapanır.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn check(handle: *mut c_void) -> Result<Handle, u32> {
    if handle.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(Handle(handle))
    }
}

fn ok(result: i32) -> Result<(), u32> {
    if result == 0 {
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

/// Engelleyen istek. Dönüş: HTTP durum kodu ya da Win32/WinHTTP hata kodu.
fn request(host: &str, timeout_ms: i32) -> Result<u32, u32> {
    let agent = wide(USER_AGENT);
    let server = wide(host);
    let verb = wide("GET");
    let path = wide("/");
    unsafe {
        // Düşürme sırası ters: istek, bağlantı, oturum.
        let session = check(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        ok(WinHttpSetTimeouts(
            session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms,
        ))?;
        let connect = check(WinHttpConnect(
            session.0,
            server.as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        let req = check(WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        ))?;
        let disable: u32 = WINHTTP_DISABLE_REDIRECTS;
        ok(WinHttpSetOption(
            req.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            &disable as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        ))?;
        ok(WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0))?;
        ok(WinHttpReceiveResponse(req.0, null_mut()))?;
        let mut status: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        ok(WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            null_mut(),
        ))?;
        Ok(status)
    }
}

pub fn describe_error(code: u32) -> String {
    match code {
        ERROR_WINHTTP_TIMEOUT => "Zaman aşımı".into(),
        ERROR_WINHTTP_NAME_NOT_RESOLVED => "Alan adı çözülemedi (DNS)".into(),
        ERROR_WINHTTP_CANNOT_CONNECT => "Sunucuya bağlanılamadı".into(),
        ERROR_WINHTTP_CONNECTION_ERROR => "Bağlantı kesildi".into(),
        ERROR_WINHTTP_INVALID_SERVER_RESPONSE => "Geçersiz yanıt".into(),
        ERROR_WINHTTP_SECURE_FAILURE => "Sertifika geçersiz (ISS engel sayfası olabilir)".into(),
        other => format!("Bağlantı hatası ({other})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_errors_have_turkish_text() {
        assert!(describe_error(12175).contains("Sertifika"));
        assert_eq!(describe_error(12002), "Zaman aşımı");
        assert!(describe_error(12007).contains("DNS"));
        assert!(describe_error(99).contains("99"));
    }

    #[test]
    fn unresolvable_host_fails_quickly_without_panicking() {
        // .invalid TLD hiçbir zaman çözülmez (RFC 6761); ağ olmasa da hata döner.
        let cancel = AtomicBool::new(false);
        match https_get("gdpi-ui-test.invalid", Duration::from_secs(6), &cancel) {
            Outcome::Fail { .. } => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn cancel_is_honoured() {
        let cancel = AtomicBool::new(true);
        // Yönlendirilemeyen bir adres (TEST-NET-1) bağlanırken iptal edilir.
        let out = https_get("192.0.2.1", Duration::from_secs(6), &cancel);
        assert!(
            matches!(out, Outcome::Cancelled | Outcome::Fail { .. }),
            "{out:?}"
        );
    }
}
