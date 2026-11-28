//! Kullanıcı ayarları: model, doğrulama, kalıcılık (settings.json) ve goodbyedpi argüman
//! oluşturucu.
//!
//! Profil üç eksenden ikisini taşır: mod (`-5`, `-9` ya da yok) ve sabit TTL (`--set-ttl N` ya da
//! yok). DNS yönlendirmesi profile bağlı değildir, ayrı bir ayardır. Yedi hazır profilin mod/TTL
//! bileşenleri windows/*.cmd dosyalarıyla birebir aynıdır; .cmd'deki DNS ayarı verildiğinde oluşan
//! komut da birebir aynıdır (bkz. testler).
//!
//! Argüman sırası sabittir: mod → ttl → `-q` → DNS (adres sonra port; IPv4 sonra IPv6) →
//! `--blacklist`. Sıra önemlidir: goodbyedpi seçenekleri sırayla işler; `-5` otomatik TTL'i açar,
//! ardından gelen `--set-ttl` onu kapatıp sabit TTL'e geçer. `--dns-port`, `--dns-addr`'dan
//! sonra gelmek zorundadır (src/goodbyedpi.c).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const SETTINGS_VERSION: u32 = 1;
pub const SETTINGS_FILE: &str = "settings.json";
pub const BLACKLIST_FILE: &str = "blacklist.txt";
pub const DEFAULT_PROFILE: &str = "default";

/// Yandex DNS'in standart dışı portu (ISS'nin UDP/53 müdahalesini atlamak için); .cmd'lerle aynı.
pub const YANDEX_V4_ADDR: &str = "77.88.8.8";
pub const YANDEX_V6_ADDR: &str = "2a02:6b8::feed:0ff";
pub const YANDEX_PORT: u32 = 1253;

/// goodbyedpi.h `HOST_MAXLEN`; blacklist satırı en az 2 karakter olmalı (blackwhitelist.c).
const HOST_MAXLEN: usize = 253;
const HOST_MINLEN: usize = 2;

// ---------------------------------------------------------------------------------------------
// Profiller

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// `-5`: HTTP/HTTPS bölme, ters sıralı yerel bölme, otomatik TTL'li sahte istek.
    Five,
    /// `-9`: `-5` gibi bölme; sahte istek TTL yerine bozuk sağlama toplamı ve eski SEQ ile,
    /// ayrıca QUIC engeli (goodbyedpi.c'de `-9` → `do_block_quic = 1`).
    Nine,
    /// Mod bayrağı yok: yalnız `--set-ttl` ile sahte istek, bölme yok.
    None,
}

impl Mode {
    fn flag(self) -> Option<&'static str> {
        match self {
            Mode::Five => Some("-5"),
            Mode::Nine => Some("-9"),
            Mode::None => None,
        }
    }

    /// Mod QUIC'i zaten engelliyor mu? Öyleyse `-q` ayrıca eklenmez.
    pub fn blocks_quic(self) -> bool {
        self == Mode::Nine
    }
}

pub struct Profile {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub mode: Mode,
    pub ttl: Option<u8>,
    /// Karşılık gelen windows/ konsol betiği.
    pub cmd: &'static str,
    /// .cmd sürümü Yandex DNS yönlendirmesiyle mi geliyor? (Eşitlik testinde kullanılır.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub cmd_dns: bool,
}

impl Profile {
    /// Mod ve TTL argümanları (DNS ve diğerleri hariç).
    pub fn core_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(flag) = self.mode.flag() {
            args.push(flag.to_string());
        }
        if let Some(ttl) = self.ttl {
            args.push("--set-ttl".to_string());
            args.push(ttl.to_string());
        }
        args
    }
}

pub const PROFILES: &[Profile] = &[
    Profile {
        id: "default",
        name: "Türkiye (varsayılan)",
        description: "Paketleri böler ve TTL'i 5 olan sahte istek gönderir. Çoğu bağlantıda ilk denenecek ayar.",
        mode: Mode::Five,
        ttl: Some(5),
        cmd: "turkey_dnsredir.cmd",
        cmd_dns: true,
    },
    Profile {
        id: "superonline-1",
        name: "Alternatif 1",
        description: "Bölme yapmaz; yalnız TTL'i 3 olan sahte istek gönderir. SuperOnline fiber için hazırlanmış yöntem.",
        mode: Mode::None,
        ttl: Some(3),
        cmd: "turkey_dnsredir_alternative_superonline.cmd",
        cmd_dns: false,
    },
    Profile {
        id: "superonline-2",
        name: "Alternatif 2",
        description: "Paketleri böler, sahte isteğin TTL'ini mesafeye göre kendisi seçer. Sabit TTL'li profillerde bazı siteler açılmıyorsa deneyin.",
        mode: Mode::Five,
        ttl: None,
        cmd: "turkey_dnsredir_alternative2_superonline.cmd",
        cmd_dns: false,
    },
    Profile {
        id: "superonline-3",
        name: "Alternatif 3",
        description: "Alternatif 1 ile aynı yöntem (yalnız TTL 3). Betik sürümü Yandex DNS ile gelir.",
        mode: Mode::None,
        ttl: Some(3),
        cmd: "turkey_dnsredir_alternative3_superonline.cmd",
        cmd_dns: true,
    },
    Profile {
        id: "superonline-4",
        name: "Alternatif 4",
        description: "Alternatif 2 ile aynı yöntem (bölme, otomatik TTL). Betik sürümü Yandex DNS ile gelir.",
        mode: Mode::Five,
        ttl: None,
        cmd: "turkey_dnsredir_alternative4_superonline.cmd",
        cmd_dns: true,
    },
    Profile {
        id: "superonline-5",
        name: "Alternatif 5",
        description: "TTL kullanmaz: sahte isteği bozuk sağlama toplamı ve eski sıra numarasıyla gönderir, QUIC'i de engeller. TTL yüzünden bazı siteler açılmıyorsa bunu deneyin.",
        mode: Mode::Nine,
        ttl: None,
        cmd: "turkey_dnsredir_alternative5_superonline.cmd",
        cmd_dns: true,
    },
    Profile {
        id: "superonline-6",
        name: "Alternatif 6",
        description: "Alternatif 5 ile aynı yöntem (TTL'siz, QUIC engelli). Betik sürümünde DNS yönlendirmesi yoktur.",
        mode: Mode::Nine,
        ttl: None,
        cmd: "turkey_dnsredir_alternative6_superonline.cmd",
        cmd_dns: false,
    },
];

pub fn find_profile(id: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.id == id)
}

fn default_profile() -> &'static Profile {
    &PROFILES[0]
}

/// Arayüze giden profil özeti (`list_profiles`).
#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Mod ve TTL argümanları, ör. "-5 --set-ttl 5".
    pub args: String,
    pub blocks_quic: bool,
    /// Aynı mod/TTL'i kullanan windows/ betiği.
    pub cmd: &'static str,
}

pub fn profile_infos() -> Vec<ProfileInfo> {
    PROFILES
        .iter()
        .map(|p| ProfileInfo {
            id: p.id,
            name: p.name,
            description: p.description,
            args: p.core_args().join(" "),
            blocks_quic: p.mode.blocks_quic(),
            cmd: p.cmd,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Ayar modeli

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsMode {
    #[default]
    Yandex,
    Custom,
    Off,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsServer {
    pub addr: String,
    /// u32: aralık dışı değer ayrıştırmada değil doğrulamada Türkçe hatayla reddedilsin.
    pub port: u32,
}

impl Default for DnsServer {
    fn default() -> Self {
        DnsServer {
            addr: String::new(),
            port: 53,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DnsSettings {
    pub mode: DnsMode,
    /// Özel DNS (IPv4, zorunlu). Yandex/Kapalı seçiliyken de saklanır.
    pub v4: DnsServer,
    /// Özel DNS (IPv6, isteğe bağlı). Boşsa IPv6 DNS istekleri yönlendirilmez.
    pub v6: Option<DnsServer>,
}

impl Default for DnsSettings {
    fn default() -> Self {
        DnsSettings {
            mode: DnsMode::Yandex,
            v4: DnsServer::default(),
            v6: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SiteList {
    pub enabled: bool,
    pub domains: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub version: u32,
    pub profile: String,
    pub dns: DnsSettings,
    pub block_quic: bool,
    pub site_list: SiteList,
    /// Arayüze giderken gerçek zamanlanmış görev durumuyla doldurulur (bkz. `autostart.rs`).
    pub autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SETTINGS_VERSION,
            profile: DEFAULT_PROFILE.to_string(),
            dns: DnsSettings::default(),
            block_quic: false,
            site_list: SiteList::default(),
            autostart: false,
        }
    }
}

/// Alan bazlı Türkçe hata iletileri; anahtarlar: "profile", "dns.v4.addr", "dns.v4.port",
/// "dns.v6.addr", "dns.v6.port", "siteList.domains", "autostart".
pub type FieldErrors = BTreeMap<String, String>;

/// Kaydetme/önizleme hatası: genel ileti ve alan bazlı ayrıntı.
#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SaveError {
    pub message: String,
    pub fields: FieldErrors,
}

impl SaveError {
    pub fn general(message: impl Into<String>) -> SaveError {
        SaveError {
            message: message.into(),
            fields: FieldErrors::new(),
        }
    }

    pub fn fields(fields: FieldErrors) -> SaveError {
        let message = if fields.len() == 1 {
            fields.values().next().cloned().unwrap_or_default()
        } else {
            "Bazı alanlar geçersiz; işaretli alanları düzeltin.".to_string()
        };
        SaveError { message, fields }
    }
}

impl Settings {
    pub fn profile(&self) -> &'static Profile {
        find_profile(&self.profile).unwrap_or_else(default_profile)
    }

    /// Kırpma, küçük harf, tekrar atma; boş IPv6 → yok. Geçersizleri atmaz (doğrulama yakalar).
    pub fn normalized(mut self) -> Settings {
        self.version = SETTINGS_VERSION;
        self.profile = self.profile.trim().to_string();
        self.dns.v4.addr = self.dns.v4.addr.trim().to_string();
        if let Some(v6) = self.dns.v6.as_mut() {
            v6.addr = v6.addr.trim().to_string();
        }
        if self.dns.v6.as_ref().is_some_and(|v6| v6.addr.is_empty()) {
            self.dns.v6 = None;
        }
        self.site_list.domains = normalize_domains(&self.site_list.domains);
        self
    }

    pub fn validate(&self) -> Result<(), FieldErrors> {
        let mut errors = FieldErrors::new();
        if find_profile(&self.profile).is_none() {
            errors.insert(
                "profile".into(),
                format!("Bilinmeyen profil: {}", self.profile),
            );
        }
        if self.dns.mode == DnsMode::Custom {
            if let Err(e) = validate_ipv4(&self.dns.v4.addr) {
                errors.insert("dns.v4.addr".into(), e);
            }
            if let Err(e) = validate_port(self.dns.v4.port) {
                errors.insert("dns.v4.port".into(), e);
            }
            if let Some(v6) = &self.dns.v6 {
                if let Err(e) = validate_ipv6(&v6.addr) {
                    errors.insert("dns.v6.addr".into(), e);
                }
                if let Err(e) = validate_port(v6.port) {
                    errors.insert("dns.v6.port".into(), e);
                }
            }
        }
        let invalid: Vec<&str> = self
            .site_list
            .domains
            .iter()
            .filter(|d| validate_domain(d).is_err())
            .map(String::as_str)
            .collect();
        if !invalid.is_empty() {
            let shown: Vec<&str> = invalid.iter().take(3).copied().collect();
            let more = if invalid.len() > 3 {
                format!(" ve {} satır daha", invalid.len() - 3)
            } else {
                String::new()
            };
            errors.insert(
                "siteList.domains".into(),
                format!("Geçersiz alan adı: {}{more}", shown.join(", ")),
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Bu ayarlarla oluşan başlatma planı. `blacklist`: site listesi kullanılacaksa dosyanın
    /// mutlak yolu (dosyayı çağıran yazar). Site listesi açık ama boşsa hata döner (goodbyedpi
    /// boş listeyle "Can't load blacklist from file!" deyip 7 koduyla çıkar).
    pub fn launch(&self, blacklist: Option<&Path>) -> Result<Launch, String> {
        self.launch_with(self.profile(), blacklist)
    }

    pub fn launch_with(
        &self,
        profile: &'static Profile,
        blacklist: Option<&Path>,
    ) -> Result<Launch, String> {
        if let Err(errors) = self.validate() {
            return Err(SaveError::fields(errors).message);
        }
        let site_list = match blacklist {
            Some(path) if self.site_list.enabled => {
                if self.site_list.domains.is_empty() {
                    return Err(
                        "Site listesi açık ama listede alan adı yok. Ayarlar'dan alan \
                                adı ekleyin ya da site listesini kapatın."
                            .into(),
                    );
                }
                Some(path)
            }
            _ => None,
        };
        let path_arg = site_list.map(|p| p.display().to_string());
        let args = build_args(profile, &self.dns, self.block_quic, path_arg.as_deref());
        Ok(Launch {
            profile_id: profile.id.to_string(),
            profile_name: profile.name.to_string(),
            dns_label: dns_label(&self.dns),
            mode_label: mode_label(&args),
            domains: if site_list.is_some() {
                self.site_list.domains.clone()
            } else {
                Vec::new()
            },
            args,
        })
    }
}

/// Bir başlatmanın tam tanımı: argümanlar ve arayüzde gösterilecek özetler.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Launch {
    pub profile_id: String,
    pub profile_name: String,
    pub args: Vec<String>,
    /// Teknik satırdaki DNS özeti; `None` = yönlendirme yok (Windows DNS'i).
    pub dns_label: Option<String>,
    /// DNS argümanları çıkarılmış mod özeti.
    pub mode_label: String,
    /// Site listesi kullanılıyorsa blacklist.txt'ye yazılan alan adları (yoksa boş).
    pub domains: Vec<String>,
}

impl Launch {
    /// Gösterim için komut satırı (boşluk içeren argümanlar tırnaklı).
    pub fn command_line(&self) -> String {
        self.args
            .iter()
            .map(|a| {
                if a.contains(' ') {
                    format!("\"{a}\"")
                } else {
                    a.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Çalışan süreçle aynı etkiyi verir mi (argümanlar ve liste içeriği)?
    pub fn same_effect(&self, other: &Launch) -> bool {
        self.args == other.args && self.domains == other.domains
    }
}

/// Tek argüman oluşturucu. Sıra: mod → ttl → `-q` → DNS → `--blacklist`.
pub fn build_args(
    profile: &Profile,
    dns: &DnsSettings,
    block_quic: bool,
    blacklist: Option<&str>,
) -> Vec<String> {
    let mut args = profile.core_args();
    if block_quic && !profile.mode.blocks_quic() {
        args.push("-q".into());
    }
    let mut push_dns = |flag_addr: &str, flag_port: &str, addr: &str, port: u32| {
        args.push(flag_addr.into());
        args.push(addr.into());
        args.push(flag_port.into());
        args.push(port.to_string());
    };
    match dns.mode {
        DnsMode::Yandex => {
            push_dns("--dns-addr", "--dns-port", YANDEX_V4_ADDR, YANDEX_PORT);
            push_dns("--dnsv6-addr", "--dnsv6-port", YANDEX_V6_ADDR, YANDEX_PORT);
        }
        DnsMode::Custom => {
            push_dns("--dns-addr", "--dns-port", &dns.v4.addr, dns.v4.port);
            if let Some(v6) = &dns.v6 {
                push_dns("--dnsv6-addr", "--dnsv6-port", &v6.addr, v6.port);
            }
        }
        DnsMode::Off => {}
    }
    if let Some(path) = blacklist {
        args.push("--blacklist".into());
        args.push(path.into());
    }
    args
}

fn dns_label(dns: &DnsSettings) -> Option<String> {
    match dns.mode {
        DnsMode::Yandex => Some(format!("{YANDEX_V4_ADDR}:{YANDEX_PORT}")),
        DnsMode::Custom => Some(format!("{}:{}", dns.v4.addr, dns.v4.port)),
        DnsMode::Off => None,
    }
}

/// DNS çiftlerini çıkarır; `--blacklist` yolunu yalnız dosya adıyla gösterir.
fn mode_label(args: &[String]) -> String {
    let mut kept = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a.starts_with("--dns") {
            i += 2;
            continue;
        }
        if a == "--blacklist" {
            kept.push(format!("--blacklist {BLACKLIST_FILE}"));
            i += 2;
            continue;
        }
        kept.push(a.clone());
        i += 1;
    }
    kept.join(" ")
}

// ---------------------------------------------------------------------------------------------
// Doğrulama

pub fn validate_ipv4(addr: &str) -> Result<(), String> {
    if addr.is_empty() {
        return Err("IPv4 adresi gerekli.".into());
    }
    match addr.parse::<Ipv4Addr>() {
        Ok(ip) if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() => {
            Err("Bu adres DNS sunucusu olarak kullanılamaz.".into())
        }
        Ok(_) => Ok(()),
        Err(_) => Err("Geçerli bir IPv4 adresi değil (ör. 1.1.1.1).".into()),
    }
}

pub fn validate_ipv6(addr: &str) -> Result<(), String> {
    match addr.parse::<Ipv6Addr>() {
        Ok(ip) if ip.is_unspecified() || ip.is_multicast() => {
            Err("Bu adres DNS sunucusu olarak kullanılamaz.".into())
        }
        Ok(_) => Ok(()),
        Err(_) => Err("Geçerli bir IPv6 adresi değil (ör. 2606:4700:4700::1111).".into()),
    }
}

pub fn validate_port(port: u32) -> Result<(), String> {
    if (1..=65535).contains(&port) {
        Ok(())
    } else {
        Err("Port 1 ile 65535 arasında olmalı.".into())
    }
}

/// Site listesi satırı: küçük harfle yazılmış geçerli bir ana bilgisayar adı (en az bir nokta).
/// goodbyedpi küçük/büyük harf dönüştürmez ve joker desteklemez; alt alan adları otomatik eşlenir.
pub fn validate_domain(domain: &str) -> Result<(), String> {
    let len = domain.len();
    if !domain.is_ascii() {
        return Err("Türkçe karakterli alan adını punycode (xn--…) biçiminde yazın.".into());
    }
    if !(HOST_MINLEN..=HOST_MAXLEN).contains(&len) {
        return Err("Alan adı 2–253 karakter olmalı.".into());
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return Err("Alan adı en az bir nokta içermeli (ör. discord.com).".into());
    }
    for label in labels {
        let ok = !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-');
        if !ok {
            return Err("Geçerli bir alan adı değil.".into());
        }
    }
    Ok(())
}

/// Kırp, küçük harfe çevir, boş satırları ve tekrarları at (sıra korunur).
pub fn normalize_domains(domains: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    domains
        .iter()
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Kalıcılık

/// Ayar dosyasının okunma sonucu.
pub struct Loaded {
    pub settings: Settings,
    /// Dosya bozuktu ya da bazı alanlar geçersizdi ve varsayılana döndürüldü.
    pub repaired: bool,
}

/// `dir/settings.json` okunur. Dosya yoksa varsayılanlar; bozuksa varsayılanlar (bozuk dosya
/// `settings.json.bak` olarak saklanır); tek tek geçersiz alanlar varsayılana döner.
pub fn load(dir: &Path) -> Loaded {
    let path = dir.join(SETTINGS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => {
            return Loaded {
                settings: Settings::default(),
                repaired: false,
            }
        }
    };
    match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) {
        Ok(Value::Object(obj)) => {
            let loaded = from_object(&obj);
            if loaded.repaired {
                backup_original(&path, dir);
            }
            loaded
        }
        _ => {
            backup_original(&path, dir);
            Loaded {
                settings: Settings::default(),
                repaired: true,
            }
        }
    }
}

/// Onarılan/ayrıştırılamayan dosyanın orijinalini `settings.json.bak` olarak saklar.
fn backup_original(path: &Path, dir: &Path) {
    let _ = fs::copy(path, dir.join(format!("{SETTINGS_FILE}.bak")));
}

/// Alan alan okur: türü bozuk alan varsayılana döner, diğerleri korunur.
fn from_object(obj: &Map<String, Value>) -> Loaded {
    let mut repaired = false;
    let defaults = Settings::default();
    let mut settings = Settings {
        version: SETTINGS_VERSION,
        profile: field(obj, "profile", defaults.profile, &mut repaired),
        dns: field(obj, "dns", defaults.dns, &mut repaired),
        block_quic: field(obj, "blockQuic", defaults.block_quic, &mut repaired),
        site_list: field(obj, "siteList", defaults.site_list, &mut repaired),
        autostart: field(obj, "autostart", defaults.autostart, &mut repaired),
    }
    .normalized();

    if let Err(errors) = settings.validate() {
        repaired = true;
        if errors.contains_key("profile") {
            settings.profile = DEFAULT_PROFILE.into();
        }
        if errors.keys().any(|k| k.starts_with("dns.")) {
            settings.dns.mode = DnsMode::Yandex;
            // Geçersiz değerler dosyada kalmasın: Özel DNS'e dönünce temiz alan görülsün.
            if errors.keys().any(|k| k.starts_with("dns.v4.")) {
                settings.dns.v4 = DnsServer::default();
            }
            if errors.keys().any(|k| k.starts_with("dns.v6.")) {
                settings.dns.v6 = None;
            }
        }
        settings
            .site_list
            .domains
            .retain(|d| validate_domain(d).is_ok());
    }
    Loaded { settings, repaired }
}

fn field<T: DeserializeOwned>(
    obj: &Map<String, Value>,
    key: &str,
    fallback: T,
    repaired: &mut bool,
) -> T {
    match obj.get(key) {
        None => fallback,
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|_| {
            *repaired = true;
            fallback
        }),
    }
}

/// Atomik yazım: geçici dosyaya yaz, sonra üzerine taşı.
pub fn save(dir: &Path, settings: &Settings) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(settings).map_err(io::Error::other)?;
    write_atomic(&dir.join(SETTINGS_FILE), json.as_bytes())
}

/// Site listesini `dir/blacklist.txt` dosyasına yazar (satır sonu `\n`) ve yolunu döndürür.
pub fn write_blacklist(dir: &Path, domains: &[String]) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join(BLACKLIST_FILE);
    let mut text = domains.join("\n");
    text.push('\n');
    write_atomic(&path, text.as_bytes())?;
    Ok(path)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// windows/ betiklerindeki argüman satırları (birebir; bkz. windows/*.cmd).
    const CMD_ARGS: &[(&str, &str)] = &[
        ("turkey_dnsredir.cmd", "-5 --set-ttl 5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253"),
        ("turkey_dnsredir_alternative_superonline.cmd", "--set-ttl 3"),
        ("turkey_dnsredir_alternative2_superonline.cmd", "-5"),
        ("turkey_dnsredir_alternative3_superonline.cmd", "--set-ttl 3 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253"),
        ("turkey_dnsredir_alternative4_superonline.cmd", "-5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253"),
        ("turkey_dnsredir_alternative5_superonline.cmd", "-9 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253"),
        ("turkey_dnsredir_alternative6_superonline.cmd", "-9"),
    ];

    fn cmd_args(name: &str) -> &'static str {
        CMD_ARGS.iter().find(|(n, _)| *n == name).unwrap().1
    }

    /// Repo'daki gerçek .cmd dosyasından `goodbyedpi.exe` sonrasını okur (varsa).
    fn read_repo_cmd(name: &str) -> Option<String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../windows")
            .join(name);
        let text = fs::read_to_string(path).ok()?;
        let line = text.lines().find(|l| l.contains("goodbyedpi.exe"))?;
        let rest = &line[line.find("goodbyedpi.exe")? + "goodbyedpi.exe".len()..];
        Some(rest.trim().to_string())
    }

    #[test]
    fn default_settings_match_todays_args_exactly() {
        let launch = Settings::default().launch(None).unwrap();
        assert_eq!(
            launch.args.join(" "),
            "-5 --set-ttl 5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253"
        );
        assert_eq!(launch.profile_name, "Türkiye (varsayılan)");
        assert_eq!(launch.dns_label.as_deref(), Some("77.88.8.8:1253"));
        assert_eq!(launch.mode_label, "-5 --set-ttl 5");
    }

    #[test]
    fn every_profile_matches_its_cmd_when_dns_matches() {
        assert_eq!(PROFILES.len(), 7);
        for p in PROFILES {
            let settings = Settings {
                profile: p.id.into(),
                dns: DnsSettings {
                    mode: if p.cmd_dns {
                        DnsMode::Yandex
                    } else {
                        DnsMode::Off
                    },
                    ..DnsSettings::default()
                },
                ..Settings::default()
            };
            let args = settings.launch(None).unwrap().args.join(" ");
            assert_eq!(args, cmd_args(p.cmd), "{}", p.id);
        }
    }

    #[test]
    fn embedded_cmd_table_matches_repo_scripts() {
        let mut checked = 0;
        for (name, expected) in CMD_ARGS {
            if let Some(actual) = read_repo_cmd(name) {
                assert_eq!(&actual, expected, "{name}");
                checked += 1;
            }
        }
        // Repo içinde çalışılıyorsa betiklerin hepsi bulunmalı.
        if Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../windows")
            .is_dir()
        {
            assert_eq!(checked, CMD_ARGS.len());
        }
    }

    #[test]
    fn argument_order_mode_ttl_quic_dns_blacklist() {
        let settings = Settings {
            block_quic: true,
            dns: DnsSettings {
                mode: DnsMode::Custom,
                v4: DnsServer {
                    addr: "1.1.1.1".into(),
                    port: 53,
                },
                v6: Some(DnsServer {
                    addr: "2606:4700:4700::1111".into(),
                    port: 5353,
                }),
            },
            site_list: SiteList {
                enabled: true,
                domains: vec!["discord.com".into()],
            },
            ..Settings::default()
        };
        let path = Path::new(r"C:\Users\A B\AppData\Roaming\app\blacklist.txt");
        let launch = settings.launch(Some(path)).unwrap();
        assert_eq!(
            launch.args,
            vec![
                "-5",
                "--set-ttl",
                "5",
                "-q",
                "--dns-addr",
                "1.1.1.1",
                "--dns-port",
                "53",
                "--dnsv6-addr",
                "2606:4700:4700::1111",
                "--dnsv6-port",
                "5353",
                "--blacklist",
                r"C:\Users\A B\AppData\Roaming\app\blacklist.txt",
            ]
        );
        assert_eq!(
            launch.mode_label,
            "-5 --set-ttl 5 -q --blacklist blacklist.txt"
        );
        assert!(launch
            .command_line()
            .ends_with(r#"--blacklist "C:\Users\A B\AppData\Roaming\app\blacklist.txt""#));
        assert_eq!(launch.domains, vec!["discord.com".to_string()]);
    }

    #[test]
    fn quic_flag_not_repeated_for_mode_nine() {
        let settings = Settings {
            profile: "superonline-6".into(),
            block_quic: true,
            dns: DnsSettings {
                mode: DnsMode::Off,
                ..DnsSettings::default()
            },
            ..Settings::default()
        };
        assert_eq!(settings.launch(None).unwrap().args, vec!["-9"]);
    }

    #[test]
    fn custom_dns_without_v6_only_redirects_v4() {
        let settings = Settings {
            dns: DnsSettings {
                mode: DnsMode::Custom,
                v4: DnsServer {
                    addr: "9.9.9.9".into(),
                    port: 53,
                },
                v6: Some(DnsServer {
                    addr: "  ".into(),
                    port: 53,
                }),
            },
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.dns.v6, None);
        assert_eq!(
            settings.launch(None).unwrap().args.join(" "),
            "-5 --set-ttl 5 --dns-addr 9.9.9.9 --dns-port 53"
        );
    }

    #[test]
    fn site_list_enabled_but_empty_blocks_start() {
        let settings = Settings {
            site_list: SiteList {
                enabled: true,
                domains: vec![],
            },
            ..Settings::default()
        };
        let err = settings
            .launch(Some(Path::new("C:\\x\\blacklist.txt")))
            .unwrap_err();
        assert!(err.contains("Site listesi"), "{err}");
        // Liste yolu verilmezse (ör. profil sınağı) liste kullanılmaz, hata da yok.
        assert!(settings.launch(None).is_ok());
    }

    #[test]
    fn domains_are_normalized() {
        let raw: Vec<String> = ["  Discord.COM ", "discord.com", "", "discord.gg", "  "]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(normalize_domains(&raw), vec!["discord.com", "discord.gg"]);
    }

    #[test]
    fn domain_validation() {
        for ok in [
            "discord.com",
            "a.b",
            "xn--kayetvar-6ya.com",
            "cdn-1.example.co.uk",
        ] {
            assert!(validate_domain(ok).is_ok(), "{ok}");
        }
        for bad in [
            "discord",
            "-a.com",
            "a-.com",
            "a..com",
            ".com",
            "a.com.",
            "under_score.com",
            "*.discord.com",
            "https://discord.com",
            "şikayetvar.com",
            "Upper.com",
            "a b.com",
        ] {
            assert!(validate_domain(bad).is_err(), "{bad}");
        }
        let label = "a".repeat(63);
        let long = format!("{}.com", [label.as_str(); 4].join("."));
        assert!(long.len() > 253);
        assert!(validate_domain(&long).is_err());
    }

    #[test]
    fn dns_validation_gives_field_errors() {
        let settings = Settings {
            dns: DnsSettings {
                mode: DnsMode::Custom,
                v4: DnsServer {
                    addr: "1.1.1".into(),
                    port: 0,
                },
                v6: Some(DnsServer {
                    addr: "zz::1".into(),
                    port: 70000,
                }),
            },
            ..Settings::default()
        };
        let errors = settings.validate().unwrap_err();
        for key in ["dns.v4.addr", "dns.v4.port", "dns.v6.addr", "dns.v6.port"] {
            assert!(errors.contains_key(key), "{key}");
        }
        assert!(validate_ipv4("").is_err());
        assert!(validate_ipv4("0.0.0.0").is_err());
        assert!(validate_ipv4("01.1.1.1").is_err());
        assert!(validate_ipv4("77.88.8.8").is_ok());
        assert!(validate_ipv6(YANDEX_V6_ADDR).is_ok());
        assert!(validate_port(1).is_ok() && validate_port(65535).is_ok());
    }

    #[test]
    fn invalid_dns_ignored_when_not_custom() {
        let settings = Settings {
            dns: DnsSettings {
                mode: DnsMode::Yandex,
                v4: DnsServer {
                    addr: "bozuk".into(),
                    port: 0,
                },
                v6: None,
            },
            ..Settings::default()
        };
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn invalid_domains_reported() {
        let settings = Settings {
            site_list: SiteList {
                enabled: false,
                domains: vec!["ok.com".into(), "bad".into()],
            },
            ..Settings::default()
        };
        let errors = settings.validate().unwrap_err();
        assert!(errors["siteList.domains"].contains("bad"));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gdpi-settings-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = temp_dir("missing");
        let loaded = load(&dir);
        assert_eq!(loaded.settings, Settings::default());
        assert!(!loaded.repaired);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_gives_defaults_and_backup() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join(SETTINGS_FILE), "{ bozuk").unwrap();
        let loaded = load(&dir);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.repaired);
        assert!(dir.join("settings.json.bak").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_and_bad_fields_fall_back_individually() {
        let dir = temp_dir("partial");
        fs::write(
            dir.join(SETTINGS_FILE),
            r#"{"profile":"superonline-5","dns":{"mode":"nope"},"blockQuic":true,
               "siteList":{"enabled":true,"domains":["Discord.com","kötü"]}}"#,
        )
        .unwrap();
        let loaded = load(&dir);
        assert!(loaded.repaired);
        let s = loaded.settings;
        assert_eq!(s.profile, "superonline-5");
        assert_eq!(s.dns, DnsSettings::default());
        assert!(s.block_quic);
        assert!(s.site_list.enabled);
        assert_eq!(s.site_list.domains, vec!["discord.com"]);
        assert_eq!(s.version, SETTINGS_VERSION);

        fs::write(dir.join(SETTINGS_FILE), r#"{"profile":"yok"}"#).unwrap();
        assert_eq!(load(&dir).settings.profile, DEFAULT_PROFILE);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn field_repair_backs_up_original_but_clean_file_does_not() {
        let dir = temp_dir("repair-bak");
        let original = r#"{"profile":"yok"}"#;
        fs::write(dir.join(SETTINGS_FILE), original).unwrap();
        let loaded = load(&dir);
        assert!(loaded.repaired);
        assert_eq!(
            fs::read_to_string(dir.join("settings.json.bak")).unwrap(),
            original
        );
        let _ = fs::remove_dir_all(&dir);

        let dir = temp_dir("clean-nobak");
        save(&dir, &Settings::default()).unwrap();
        let loaded = load(&dir);
        assert!(!loaded.repaired);
        assert!(!dir.join("settings.json.bak").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_resets_invalid_custom_dns_values() {
        let dir = temp_dir("dns-repair");
        fs::write(
            dir.join(SETTINGS_FILE),
            r#"{"dns":{"mode":"custom","v4":{"addr":"1.1.1","port":0},
               "v6":{"addr":"zz::1","port":70000}}}"#,
        )
        .unwrap();
        let s = load(&dir).settings;
        assert_eq!(s.dns, DnsSettings::default());
        assert_eq!(s.dns.v4, DnsServer::default());
        assert_eq!(s.dns.v6, None);

        // Yalnız IPv6 geçersizse geçerli IPv4 korunur.
        fs::write(
            dir.join(SETTINGS_FILE),
            r#"{"dns":{"mode":"custom","v4":{"addr":"9.9.9.9","port":53},
               "v6":{"addr":"zz::1","port":53}}}"#,
        )
        .unwrap();
        let s = load(&dir).settings;
        assert_eq!(s.dns.mode, DnsMode::Yandex);
        assert_eq!(s.dns.v4.addr, "9.9.9.9");
        assert_eq!(s.dns.v6, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_then_load_roundtrip_and_blacklist_file() {
        let dir = temp_dir("roundtrip");
        let settings = Settings {
            profile: "superonline-2".into(),
            block_quic: true,
            site_list: SiteList {
                enabled: true,
                domains: vec!["discord.com".into(), "discord.gg".into()],
            },
            ..Settings::default()
        };
        save(&dir, &settings).unwrap();
        let text = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(text.contains("\"version\": 1"), "{text}");
        assert!(text.contains("\"blockQuic\": true"), "{text}");
        assert_eq!(load(&dir).settings, settings);

        let path = write_blacklist(&dir, &settings.site_list.domains).unwrap();
        assert!(path.is_absolute());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "discord.com\ndiscord.gg\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_infos_have_turkish_text() {
        let infos = profile_infos();
        assert_eq!(infos[0].name, "Türkiye (varsayılan)");
        assert_eq!(infos[0].args, "-5 --set-ttl 5");
        assert!(infos.iter().all(|i| !i.description.is_empty()));
        // README "2 ve 4 TTL içermez" der; gerçekte TTL mekanizması olmayanlar 5 ve 6'dır.
        let ttl_free: Vec<&str> = PROFILES
            .iter()
            .filter(|p| p.ttl.is_none() && p.mode != Mode::Five)
            .map(|p| p.id)
            .collect();
        assert_eq!(ttl_free, vec!["superonline-5", "superonline-6"]);
    }
}
