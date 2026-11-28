# GoodbyeDPI arayüzü (Tauri 2)

GoodbyeDPI-Turkey'i tek düğmeyle başlatıp durduran küçük Windows uygulaması. Ana ekranda şalter,
sağ üstteki "Ayarlar" ile profil, DNS, QUIC, site listesi, Windows ile başlatma ve profil sınağı.
Varsayılan ayarlar (`Türkiye (varsayılan)` profili + Yandex DNS) `windows/turkey_dnsredir.cmd` ile
aynı argümanları üretir:
`-5 --set-ttl 5 --dns-addr 77.88.8.8 --dns-port 1253 --dnsv6-addr 2a02:6b8::feed:0ff --dnsv6-port 1253`.

## Gereksinimler

- Windows 10/11 x64
- Node 20+ ve npm
- Rust (stable, MSVC hedefi) ve Visual Studio Build Tools (C++ iş yükü)

## Geliştirme

```powershell
cd app
npm install
npm run tauri dev
```

Uygulama manifestinde `requireAdministrator` var (WinDivert sürücüsü yönetici ister). Bu yüzden
`tauri dev` komutunu **yönetici olarak açılmış** bir terminalden çalıştırın. Aksi halde uygulama
(`.cargo/config.toml` içindeki `__COMPAT_LAYER=RunAsInvoker` nedeniyle) yönetici olmadan açılır ve
başlatma "Erişim reddedildi" hatası verir. Yalnızca arayüzü denemek için `npm run dev` ile tarayıcıda açabilirsiniz
(Rust komutları orada yoktur, başlangıç durumu görünür).

## Derleme

```powershell
npm run build          # yalnızca frontend (tsc + vite)
npm run tauri build    # NSIS kurulum paketi, src-tauri/target/release/bundle/nsis
```

Uygulama her profilde (debug dahil) Windows GUI alt sistemiyle derlenir; yanında konsol penceresi
açılmaz. Bu yüzden Rust tarafında `println!`/`eprintln!` çıktısı görünmez.

## Testler

```powershell
cd app/src-tauri
cargo test                                   # birim, ConPTY ve argüman/.cmd eşitliği testleri (yönetici gerekmez)
cargo run --example conpty_probe -- out.txt  # GUI alt sistemli ConPTY sondası (Ctrl+C dahil), rapor out.txt'ye
```

tauri-build manifesti (`requireAdministrator`) test ikililerine de gömer. `src-tauri/.cargo/config.toml`
cargo'nun başlattığı süreçlere `__COMPAT_LAYER=RunAsInvoker` verir; böylece testler yönetici olmayan
terminalde de çalışır. Kurulan uygulamayı etkilemez.

Tepsi ikonları `src-tauri/icons/tray/tray-{off,on}.svg` kaynaklarından önceden üretilmiş PNG'lerdir
(derlemede üretilmez, `include_bytes!` ile gömülür). SVG değişirse yeniden üretin:

```powershell
npx tauri icon src-tauri/icons/tray/tray-off.svg -o <geçici-klasör> -p 16 -p 32
# 16x16.png -> tray-off-16.png, 32x32.png -> tray-off-32.png (aynısı tray-on için)
```

## Binary'lerin kaynağı

`src-tauri/resources/goodbyedpi/x86_64/` altındaki `goodbyedpi.exe`, `WinDivert.dll`, `WinDivert64.sys`
ve lisanslar, GoodbyeDPI-Turkey'in resmi `release-0.2.3rc3-turkey` sürümünden (GoodbyeDPI 0.2.3rc3,
WinDivert 2.2) alınmıştır; kaynak URL ve SHA256 değerleri `resources/goodbyedpi/SOURCE.txt` içindedir.
`tauri.conf.json` içindeki `bundle.resources` bu klasörü pakete ekler; çalışırken
`resource_dir()/goodbyedpi/x86_64/goodbyedpi.exe` yolundan çözülür. Klasör boşsa derleme ve başlatma
başarısız olur.

## Davranış notları

- `goodbyedpi.exe` bir sözde konsol (ConPTY) altında, görünür pencere olmadan açılır ve bir Job Object'e
  (`KILL_ON_JOB_CLOSE`) bağlanır; uygulama çökse bile `goodbyedpi.exe` ölür. Uygulama çıkarken
  (tepsideki "Çıkış") önce temiz durdurulur.
- ConPTY sayesinde stdout konsol sayılır ve C çalışma zamanı tamponlamaz; çıktı satırları anında gelir.
- "Etkin" tespiti: "Filter activated, GoodbyeDPI is now running!" satırı. Yalnız güvenlik ağı olarak
  25 sn hayatta kalma (hata satırı görüldüyse asla). WinDivert hizmet durumu kullanılmaz.
- "Error opening filter: N" görülünce süreç hemen sonlandırılır ve N'ye göre Türkçe mesaj gösterilir.
- Durdurma: önce Ctrl+C (temiz kapanış), 1,5 sn içinde çıkmazsa sonlandırma. Windows'ta "Ctrl+C'yi
  yok say" bayrağı üst süreçten alt sürece kalıtılır (ör. `CREATE_NEW_PROCESS_GROUP` ile açılmış bir
  kabuk ya da başlatıcı); bu yüzden uygulama `goodbyedpi.exe`'yi başlatmadan hemen önce bayrağı kendi
  sürecinde temizler, aksi hâlde Ctrl+C sessizce yok sayılırdı (`conpty.rs`, `allow_ctrl_c_in_children`).
- Başka bir `goodbyedpi.exe` zaten çalışıyorsa başlatılmaz, kullanıcıya bildirilir.
- Durum olayı: `gdpi://state` (`idle | starting | running | stopping | error`, ayrıca profil adı, DNS,
  mod, tam argümanlar ve sınak kilidi). Ayrıntı: `src-tauri/src/runner.rs` ve
  `src-tauri/src/conpty.rs` başlıkları.
- Komutlar: `start`, `stop`, `status`, `restart`, `get_settings`, `save_settings` (alan bazlı Türkçe
  hata döner), `list_profiles`, `preview_args`, `probe_start`, `probe_cancel`, `probe_status`.

## Ayarlar

Ayarlar ana ekranın sağ üstündeki "Ayarlar" ile açılır; "Geri" ya da Esc ile ana ekrana dönülür.
Her değişiklik anında kaydedilir (metin alanları odaktan çıkınca). Geçersiz bir değer kaydedilmez,
alanın altında Türkçe hata gösterilir. GoodbyeDPI çalışırken yapılan değişiklik yeniden başlatınca
geçerli olur; arayüz bunu bildirir ve "Şimdi yeniden başlat" (durdur → başlat) sunar.

Dosya: `%APPDATA%\app.goodbyedpi.turkey\settings.json` (Tauri `app_config_dir`). Örnek:

```json
{
  "version": 1,
  "profile": "default",
  "dns": { "mode": "yandex", "v4": { "addr": "", "port": 53 }, "v6": null },
  "blockQuic": false,
  "siteList": { "enabled": false, "domains": [] },
  "autostart": false
}
```

Dosya yoksa varsayılanlar kullanılır. JSON bozuksa varsayılanlara dönülür ve bozuk dosya
`settings.json.bak` olarak saklanır; tek tek geçersiz alanlar (bilinmeyen profil, geçersiz özel DNS,
geçersiz alan adı) yalnız kendileri varsayılana döner. `autostart` dosyada bilgi amaçlıdır; arayüz
her zaman gerçek zamanlanmış görev durumunu gösterir.

### Profiller

Profil iki eksendir: mod (`-5`, `-9` ya da yok) ve sabit TTL (`--set-ttl N` ya da yok). DNS ayrı bir
ayardır. Yedi profilin mod/TTL'i `windows/` betikleriyle birebir aynıdır; betikteki DNS ayarı
verildiğinde komut da birebir aynıdır (`settings.rs` testleri repo'daki .cmd dosyalarıyla karşılaştırır).

| Profil | Argüman | Betik | Not |
|---|---|---|---|
| Türkiye (varsayılan) | `-5 --set-ttl 5` | `turkey_dnsredir.cmd` (Yandex DNS) | Bölme + TTL 5 sahte istek |
| Alternatif 1 | `--set-ttl 3` | `..._alternative_superonline.cmd` | Bölme yok, yalnız TTL 3 sahte istek |
| Alternatif 2 | `-5` | `..._alternative2_superonline.cmd` | Bölme + otomatik TTL |
| Alternatif 3 | `--set-ttl 3` | `..._alternative3_superonline.cmd` (Yandex DNS) | Alternatif 1 ile aynı yöntem |
| Alternatif 4 | `-5` | `..._alternative4_superonline.cmd` (Yandex DNS) | Alternatif 2 ile aynı yöntem |
| Alternatif 5 | `-9` | `..._alternative5_superonline.cmd` (Yandex DNS) | TTL yok: bozuk sağlama toplamı + eski SEQ, QUIC engelli |
| Alternatif 6 | `-9` | `..._alternative6_superonline.cmd` | Alternatif 5 ile aynı yöntem |

Not: Ana README "TTL içermeyen 2 ve 4" der; 2 ve 4 açık `--set-ttl` içermez ama `-5` otomatik TTL
kullanır (src/goodbyedpi.c). TTL mekanizması hiç olmayanlar `-9` kullanan 5 ve 6'dır.

### Argüman sırası

Tek oluşturucu (`settings::build_args`), sıra: mod → `--set-ttl` → `-q` → DNS (`--dns-addr`,
`--dns-port`, sonra `--dnsv6-addr`, `--dnsv6-port`) → `--blacklist <mutlak yol>`. Sıra önemlidir:
`-5` otomatik TTL'i açar, ardından gelen `--set-ttl` sabit TTL'e geçirir; `--dns-port` ancak
`--dns-addr`'dan sonra kabul edilir. `-9` QUIC'i zaten engellediği için `-q` o profillerde eklenmez.
Ayarların en altındaki "Oluşan komut" tam komutu gösterir.

### DNS

- **Yandex (önerilen):** `77.88.8.8:1253` ve `[2a02:6b8::feed:0ff]:1253` (betiklerle aynı).
- **Özel:** IPv4 adresi + port (1–65535) zorunlu; IPv6 adresi + port isteğe bağlı (boşsa IPv6 DNS
  istekleri yönlendirilmez). Port 53 varsayılan.
- **Kapalı:** DNS yönlendirilmez; ISS DNS'i engelli siteleri yanlış adrese çözebilir, Windows DNS'inin
  elle değiştirilmesi gerekebilir. GoodbyeDPI yalnız UDP 53 DNS isteklerini yönlendirir; tarayıcıların
  "güvenli DNS" (DoH) özelliği bundan etkilenmez.

### QUIC engelle

`-q`: UDP/443 (QUIC/HTTP3) düşürülür, tarayıcı TCP'ye döner ve GoodbyeDPI bağlantıyı işleyebilir
(YouTube/Google için).

### Site listesi

Açıkken GoodbyeDPI hileleri yalnız listedeki alan adlarına (ve alt alan adlarına) uygulanır. Satırlar
kırpılır, küçük harfe çevrilir, tekrarlar atılır; geçersiz satır (ör. `_`, joker, şema, nokta içermeyen
ad, 2–253 karakter dışı, ASCII dışı — Türkçe karakterli ad punycode `xn--` olarak yazılmalı) kaydedilmez
ve kutuda işaretlenir. Başlatırken liste `%APPDATA%\app.goodbyedpi.turkey\blacklist.txt` dosyasına
(`\n` ile) yazılır ve `--blacklist` ile mutlak yolu verilir (goodbyedpi dosyayı `fopen` ile açar;
yol ASCII dışı karakter içeriyorsa 8.3 kısa yolu verilir). Liste açık ama boşsa başlatma Türkçe
hatayla engellenir (goodbyedpi boş listeyle `Can't load blacklist from file!` deyip 7 koduyla çıkar).

## Windows ile başlat

Manifest `requireAdministrator` olduğu için `Run` anahtarı her oturum açılışında UAC'ye takılır. Bunun
yerine bir Zamanlanmış Görev kullanılır:

- Ad: `GoodbyeDPI Turkey UI` (kök klasör), `schtasks /Create /XML ... /F` ile oluşturulur,
  `/Delete /F` ile kaldırılır, `/Query /XML` ile okunur.
- Tetikleyici: yalnız mevcut kullanıcının oturum açılışı (`LogonTrigger`, `DOMAIN\kullanıcı`).
- `RunLevel HighestAvailable`, `LogonType InteractiveToken`: yönetici kullanıcıda UAC sorulmadan
  yükseltilmiş açılır.
- Komut: uygulama exe'si + `--hidden` (pencere açılmaz, yalnız tepsi). GoodbyeDPI kendiliğinden
  başlatılmaz.
- `DisallowStartIfOnBatteries=false`, `StopIfGoingOnBatteries=false`, `ExecutionTimeLimit=PT0S`,
  `MultipleInstancesPolicy=IgnoreNew`, `Priority=4` (görevlerin varsayılanı 7 "normalin altı"dır ve
  alt süreç `goodbyedpi.exe`'ye kalıtılırdı).
- Arayüzdeki anahtar gerçek görev durumundan okunur (görev ya da tetikleyici devre dışıysa kapalı).
- Uygulama her açılışta görevin gösterdiği exe'yi kontrol eder; uygulama taşınmışsa görevi yeni yola
  göre yeniden oluşturur.
- `--hidden` ile açılışta pencere hiç gösterilmez (`tauri.conf.json`'da `visible: false`, kurulumda
  gerekirse gösterilir). Uygulama zaten açıkken `--hidden` ile ikinci kez başlatılırsa tek örnek
  eklentisi pencereyi öne getirmez.

## Profil sınağı

Ayarlar'ın en altında bir adres (varsayılan `discord.com`) girilip "Sına" ile başlatılır:

1. Çalışan GoodbyeDPI durdurulur.
2. GoodbyeDPI kapalıyken bir kez denenir (referans: engel var mı?).
3. Farklı komut üreten her profil için (aynı komutu üreten profiller — 1/3, 2/4, 5/6 — bir kez
   denenir ve satırda birlikte gösterilir): kayıtlı DNS ve QUIC ayarlarıyla başlatılır, "Filter
   activated" beklenir, DNS önbelleği temizlenir (`ipconfig /flushdns`), `https://<adres>/` istenir,
   süre ölçülür, durdurulur.
4. Sonuçta en hızlı başarılı profil "Önerilen" olarak işaretlenir; "Bu profili kullan" profili kaydeder.
5. Bitince (iptal dahil) önceden çalışıyorduysa kayıtlı ayarlarla yeniden başlatılır.

Başarı: TLS el sıkışması Windows sertifika deposuna göre geçerli sertifikayla tamamlandı ve bir HTTP
yanıtı alındı (durum kodu fark etmez, yönlendirme izlenmez). ISS engel sayfasının sertifikası
başarısız sayılır. Zaman aşımı 6 sn. Site listesi sınama sırasında kullanılmaz (her profil listesiz
denenir). Sınak sürerken ana şalter ve tepsideki Başlat/Durdur kilitlidir; ilerleme `gdpi://probe`
olayıyla gelir ve sınak iptal edilebilir. Bir profil hiç başlatılamazsa (ör. sürücü hatası) sınak
durur ve nedeni gösterilir.

HTTP istemcisi: WinHTTP (`windows-sys`'in `Win32_Networking_WinHttp` özelliği). Windows'ta yerleşik,
TLS'i Schannel ile yapar ve sertifikayı Windows deposuna göre doğrular; yeni crate eklemez
(reqwest + native-tls aynı doğrulamayı verirdi ama tokio/hyper yığınını derlemeye katardı). Proxy
kullanılmaz (doğrudan bağlantı).

## Sistem tepsisi

- Tepsi ikonu her zaman görünür. Kapalıyken gri anahtar, etkinken kehribar (#f2b441) anahtar.
  İpucu durumu gösterir: "GoodbyeDPI — Kapalı / Başlatılıyor… / Etkin / Durduruluyor… / Hata".
- Sol tık: pencere gizliyse gösterir ve öne getirir, görünürse gizler.
- Sağ tık menüsü: "Başlat" / "Durdur" (geçiş sırasında ve profil sınağı sürerken devre dışı; arayüz
  şalteriyle aynı yoldan, kayıtlı ayarlarla başlatır), "Pencereyi göster", "Çıkış".
- Pencerenin X düğmesi (ve Alt+F4) ile küçültme düğmesi uygulamayı kapatmaz: pencere gizlenir, görev
  çubuğundan kalkar, GoodbyeDPI çalışmaya devam eder. Arayüz tepsiden yapılan başlat/durdur
  işlemlerini `gdpi://state` olayıyla anında yansıtır.
- Gerçek çıkış yalnız tepsideki "Çıkış" ile: önce `goodbyedpi.exe` durdurulur (Ctrl+C, 1 sn içinde
  çıkmazsa sonlandırma), sonra uygulama kapanır. Uygulama başka bir yoldan kapanırsa (`RunEvent::Exit`)
  aynı durdurma yine çalışır; Job Object son güvencedir.
- Tepsi ikonu kurulamazsa (beklenmez) pencere kapatma eskisi gibi uygulamayı kapatır.
- Tek örnek (`tauri-plugin-single-instance`): uygulama ikinci kez açılırsa yeni kopya hemen çıkar ve
  mevcut pencere gösterilip öne getirilir. Eklenti oturum içi adlandırılmış bir mutex ve `WM_COPYDATA`
  kullanır; iki kopya da manifest gereği yönetici olarak (aynı bütünlük düzeyinde) çalıştığı için UIPI
  mesajı engellemez. Not: ikinci açılışta UAC onayı yine sorulur (manifest `requireAdministrator`);
  onay verilmezse yeni kopya hiç başlamaz ve mevcut pencere öne gelmez.
