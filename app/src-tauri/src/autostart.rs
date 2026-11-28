//! "Windows ile başlat": Zamanlanmış Görev.
//!
//! Uygulama manifesti `requireAdministrator` olduğu için `HKCU\...\Run` anahtarı her oturum
//! açılışında UAC onayı ister (ya da hiç açılmaz). Bunun yerine yalnız mevcut kullanıcının oturum
//! açılışında, "en yüksek ayrıcalıklarla" (RunLevel HighestAvailable) çalışan bir görev kurulur;
//! yönetici kullanıcıda UAC sorulmadan yükseltilmiş açılır. Komut: exe yolu + `--hidden`
//! (pencere açılmaz, yalnız tepsi). GoodbyeDPI kendiliğinden başlatılmaz.
//!
//! Görev `schtasks /Create /XML` ile oluşturulur, `/Delete /F` ile kaldırılır, `/Query /XML` ile
//! okunur. Arayüzdeki anahtar her zaman gerçek görev durumundan okunur.

use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub const TASK_NAME: &str = "GoodbyeDPI Turkey UI";
pub const HIDDEN_ARG: &str = "--hidden";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Kurulu görevden okunan bilgiler.
#[derive(Debug, PartialEq, Eq)]
pub struct TaskInfo {
    /// Görev ve oturum açma tetikleyicisi etkin mi?
    pub enabled: bool,
    pub command: Option<String>,
    pub arguments: Option<String>,
}

impl TaskInfo {
    /// Görev bu exe'yi `--hidden` ile mi çalıştırıyor?
    pub fn points_to(&self, exe: &Path) -> bool {
        let same_exe = self
            .command
            .as_deref()
            .is_some_and(|c| same_path(c, &exe.display().to_string()));
        same_exe && self.arguments.as_deref().map(str::trim) == Some(HIDDEN_ARG)
    }
}

/// Uygulamanın kendi exe yolu (`\\?\` öneki olmadan).
pub fn current_exe() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let s = exe.to_string_lossy();
    Ok(match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => exe,
    })
}

fn schtasks(args: &[&str]) -> io::Result<Output> {
    Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
}

fn output_text(out: &Output) -> String {
    let mut text = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if text.is_empty() {
        text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    text
}

/// Görev kurulu mu, kuruluysa ne çalıştırıyor? Görev yoksa `Ok(None)`.
pub fn query() -> Result<Option<TaskInfo>, String> {
    let out = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"])
        .map_err(|e| format!("schtasks çalıştırılamadı: {e}"))?;
    if !out.status.success() {
        // Görev yok (ya da okunamıyor): kapalı say.
        return Ok(None);
    }
    Ok(Some(parse_task_xml(&String::from_utf8_lossy(&out.stdout))))
}

/// Görev etkin mi? Okunamazsa kapalı sayılır.
pub fn is_enabled() -> bool {
    matches!(query(), Ok(Some(info)) if info.enabled)
}

/// Görevi oluşturur ya da günceller (`/F`).
pub fn enable(exe: &Path) -> Result<(), String> {
    let user = current_user().ok_or("Kullanıcı adı okunamadı; görev oluşturulamadı.")?;
    let xml = task_xml(exe, &user);
    let path = std::env::temp_dir().join(format!("gdpi-ui-task-{}.xml", std::process::id()));
    fs::write(&path, utf16_with_bom(&xml)).map_err(|e| format!("Görev dosyası yazılamadı: {e}"))?;
    let path_text = path.display().to_string();
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &path_text, "/F"]);
    let _ = fs::remove_file(&path);
    let out = result.map_err(|e| format!("schtasks çalıştırılamadı: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Zamanlanmış görev oluşturulamadı: {}",
            output_text(&out)
        ))
    }
}

/// Görevi kaldırır. Zaten yoksa hata sayılmaz.
pub fn disable() -> Result<(), String> {
    if query()?.is_none() {
        return Ok(());
    }
    let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])
        .map_err(|e| format!("schtasks çalıştırılamadı: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Zamanlanmış görev kaldırılamadı: {}",
            output_text(&out)
        ))
    }
}

/// İstenen duruma getirir.
pub fn set(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = current_exe().map_err(|e| format!("Uygulama yolu okunamadı: {e}"))?;
        enable(&exe)
    } else {
        disable()
    }
}

/// Görev kuruluysa ama başka bir exe'yi gösteriyorsa (uygulama taşınmış/yeniden kurulmuş)
/// bu exe'ye göre yeniden oluşturur. Uygulama açılışında arka planda çağrılır.
pub fn refresh_if_moved() {
    let Ok(Some(info)) = query() else { return };
    let Ok(exe) = current_exe() else { return };
    if info.enabled && !info.points_to(&exe) {
        let _ = enable(&exe);
    }
}

/// `DOMAIN\kullanıcı` (görevin yalnız bu kullanıcının oturum açılışında çalışması için).
fn current_user() -> Option<String> {
    let user = std::env::var("USERNAME").ok().filter(|u| !u.is_empty())?;
    Some(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{user}"),
        _ => user,
    })
}

fn utf16_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Görev tanımı (Task Scheduler şeması 1.2). Priority 4 = normal: varsayılan 7 (normalin altı)
/// alt süreçlere (goodbyedpi.exe) kalıtılır ve yük altında paket işlemeyi geciktirebilir.
pub fn task_xml(exe: &Path, user: &str) -> String {
    let exe_text = exe.display().to_string();
    let dir = exe
        .parent()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let exe_x = xml_escape(&exe_text);
    let dir_x = xml_escape(&dir);
    let user_x = xml_escape(user);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>GoodbyeDPI arayüzünü oturum açılınca tepside başlatır (GoodbyeDPI'ı kendiliğinden açmaz).</Description>
    <URI>\{TASK_NAME}</URI>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user_x}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user_x}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe_x}</Command>
      <Arguments>{HIDDEN_ARG}</Arguments>
      <WorkingDirectory>{dir_x}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    Some(&xml[start..end])
}

/// `schtasks /Query /XML` çıktısını okur. Görev ve oturum açma tetikleyicisi etkin değilse
/// (`<Enabled>false</Enabled>`) kapalı sayılır.
pub fn parse_task_xml(xml: &str) -> TaskInfo {
    let settings_enabled = tag(xml, "Settings")
        .and_then(|s| tag(s, "Enabled"))
        .map_or(true, |v| v.trim() != "false");
    let trigger_enabled = tag(xml, "LogonTrigger")
        .map(|t| tag(t, "Enabled").map_or(true, |v| v.trim() != "false"))
        .unwrap_or(false);
    TaskInfo {
        enabled: settings_enabled && trigger_enabled,
        command: tag(xml, "Command").map(|c| xml_unescape(c.trim()).trim_matches('"').to_string()),
        arguments: tag(xml, "Arguments").map(|a| xml_unescape(a.trim())),
    }
}

/// Yol karşılaştırması: büyük/küçük harf duyarsız. schtasks çıktısı 8 bitlik kod sayfasında
/// geldiği için ASCII dışı karakterler bozulabilir; her ASCII dışı dizi tek '?' sayılır.
fn same_path(a: &str, b: &str) -> bool {
    fn skeleton(s: &str) -> String {
        let mut out = String::new();
        let mut in_non_ascii = false;
        for c in s.chars() {
            if c.is_ascii() {
                out.push(c.to_ascii_lowercase());
                in_non_ascii = false;
            } else if !in_non_ascii {
                out.push('?');
                in_non_ascii = true;
            }
        }
        out.replace('/', "\\")
    }
    skeleton(a) == skeleton(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_contains_required_settings() {
        let exe = Path::new(r"C:\Program Files\GoodbyeDPI\goodbyedpi-app.exe");
        let xml = task_xml(exe, r"PC\ali");
        for needle in [
            "<LogonTrigger>",
            r"<UserId>PC\ali</UserId>",
            "<RunLevel>HighestAvailable</RunLevel>",
            "<LogonType>InteractiveToken</LogonType>",
            "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
            "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
            r"<Command>C:\Program Files\GoodbyeDPI\goodbyedpi-app.exe</Command>",
            "<Arguments>--hidden</Arguments>",
            r"<WorkingDirectory>C:\Program Files\GoodbyeDPI</WorkingDirectory>",
            r"<URI>\GoodbyeDPI Turkey UI</URI>",
        ] {
            assert!(xml.contains(needle), "{needle}\n{xml}");
        }
        let bytes = utf16_with_bom(&xml);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
    }

    #[test]
    fn xml_escapes_and_roundtrips_through_parser() {
        let exe = Path::new(r"C:\Apps\A&B <x>\app.exe");
        let xml = task_xml(exe, r"PC\o'neil");
        assert!(xml.contains(r"C:\Apps\A&amp;B &lt;x&gt;\app.exe"));
        assert!(xml.contains("o&apos;neil"));
        let info = parse_task_xml(&xml);
        assert!(info.enabled);
        assert_eq!(info.command.as_deref(), Some(r"C:\Apps\A&B <x>\app.exe"));
        assert!(info.points_to(exe));
        assert!(!info.points_to(Path::new(r"C:\Other\app.exe")));
    }

    #[test]
    fn disabled_task_or_trigger_reads_as_off() {
        let exe = Path::new(r"C:\a\app.exe");
        let xml = task_xml(exe, "PC\\u");
        let off = xml.replacen(
            "<AllowStartOnDemand>true</AllowStartOnDemand>\n    <Enabled>true</Enabled>",
            "<AllowStartOnDemand>true</AllowStartOnDemand>\n    <Enabled>false</Enabled>",
            1,
        );
        assert!(!parse_task_xml(&off).enabled);
        let trig_off = xml.replacen("<Enabled>true</Enabled>", "<Enabled>false</Enabled>", 1);
        assert!(!parse_task_xml(&trig_off).enabled);
    }

    #[test]
    fn path_comparison_tolerates_case_and_codepage() {
        assert!(same_path(r"c:\apps\APP.exe", r"C:\Apps\app.exe"));
        assert!(same_path(
            r"C:\Users\Ş�kr�\app.exe",
            r"C:\Users\Şükrü\app.exe"
        ));
        assert!(!same_path(r"C:\a\app.exe", r"C:\b\app.exe"));
    }
}
