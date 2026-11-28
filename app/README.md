# GoodbyeDPI arayüzü (Tauri 2)

GoodbyeDPI-Turkey'i tek düğmeyle başlatıp durduran küçük Windows uygulaması. Tek ekran, tek işlev.
Varsayılan mod `windows/turkey_dnsredir.cmd` ile aynı argümanları kullanır:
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

## Testler

```powershell
cd app/src-tauri
cargo test                                   # birim + ConPTY testleri (yönetici gerekmez)
cargo run --example conpty_probe -- out.txt  # GUI alt sistemli ConPTY sondası, rapor out.txt'ye
```

tauri-build manifesti (`requireAdministrator`) test ikililerine de gömer. `src-tauri/.cargo/config.toml`
cargo'nun başlattığı süreçlere `__COMPAT_LAYER=RunAsInvoker` verir; böylece testler yönetici olmayan
terminalde de çalışır. Kurulan uygulamayı etkilemez.

## Binary'lerin kaynağı

`src-tauri/resources/goodbyedpi/x86_64/` altındaki `goodbyedpi.exe`, `WinDivert.dll`, `WinDivert64.sys`
ve lisanslar, GoodbyeDPI-Turkey'in resmi `release-0.2.3rc3-turkey` sürümünden (GoodbyeDPI 0.2.3rc3,
WinDivert 2.2) alınmıştır; kaynak URL ve SHA256 değerleri `resources/goodbyedpi/SOURCE.txt` içindedir.
`tauri.conf.json` içindeki `bundle.resources` bu klasörü pakete ekler; çalışırken
`resource_dir()/goodbyedpi/x86_64/goodbyedpi.exe` yolundan çözülür. Klasör boşsa derleme ve başlatma
başarısız olur.

## Davranış notları

- `goodbyedpi.exe` bir sözde konsol (ConPTY) altında, görünür pencere olmadan açılır ve bir Job Object'e
  (`KILL_ON_JOB_CLOSE`) bağlanır; uygulama çökse bile `goodbyedpi.exe` ölür. Pencere kapanınca ve
  uygulama çıkarken de durdurulur.
- ConPTY sayesinde stdout konsol sayılır ve C çalışma zamanı tamponlamaz; çıktı satırları anında gelir.
- "Etkin" tespiti: "Filter activated, GoodbyeDPI is now running!" satırı. Yalnız güvenlik ağı olarak
  25 sn hayatta kalma (hata satırı görüldüyse asla). WinDivert hizmet durumu kullanılmaz.
- "Error opening filter: N" görülünce süreç hemen sonlandırılır ve N'ye göre Türkçe mesaj gösterilir.
- Durdurma: önce Ctrl+C (temiz kapanış), 1,5 sn içinde çıkmazsa sonlandırma.
- Başka bir `goodbyedpi.exe` zaten çalışıyorsa başlatılmaz, kullanıcıya bildirilir.
- Durum olayı: `gdpi://state` (`idle | starting | running | stopping | error`). Ayrıntı:
  `src-tauri/src/runner.rs` ve `src-tauri/src/conpty.rs` başlıkları.