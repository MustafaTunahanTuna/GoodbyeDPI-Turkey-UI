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

Uygulama her profilde (debug dahil) Windows GUI alt sistemiyle derlenir; yanında konsol penceresi
açılmaz. Bu yüzden Rust tarafında `println!`/`eprintln!` çıktısı görünmez.

## Testler

```powershell
cd app/src-tauri
cargo test                                   # birim + ConPTY testleri (yönetici gerekmez)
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
- Durum olayı: `gdpi://state` (`idle | starting | running | stopping | error`). Ayrıntı:
  `src-tauri/src/runner.rs` ve `src-tauri/src/conpty.rs` başlıkları.

## Sistem tepsisi

- Tepsi ikonu her zaman görünür. Kapalıyken gri anahtar, etkinken kehribar (#f2b441) anahtar.
  İpucu durumu gösterir: "GoodbyeDPI — Kapalı / Başlatılıyor… / Etkin / Durduruluyor… / Hata".
- Sol tık: pencere gizliyse gösterir ve öne getirir, görünürse gizler.
- Sağ tık menüsü: "Başlat" / "Durdur" (geçiş sırasında devre dışı; son kullanılan modla başlatır),
  "Pencereyi göster", "Çıkış".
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
