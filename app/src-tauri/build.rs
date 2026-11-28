fn main() {
    // Uygulama yönetici olarak açılır (requireAdministrator) ve Common-Controls v6
    // bağımlılığını taşır; manifest tek kaynaktan, windows-app-manifest.xml'den gelir.
    //
    // Manifest exe'ye bayt bayt gömülür. ASCII dışı bir bayt (ör. Türkçe karakterli bir yorum)
    // Windows yan yana (SxS) yükleyicisinin "geçersiz XML" hatasıyla uygulamanın hiç
    // açılmamasına yol açar; bu yüzden derleme burada durdurulur.
    const MANIFEST: &str = include_str!("windows-app-manifest.xml");
    if let Some((i, c)) = MANIFEST.char_indices().find(|(_, c)| !c.is_ascii()) {
        panic!("windows-app-manifest.xml yalnız ASCII olmalı; bayt {i}'de '{c}' var");
    }
    println!("cargo:rerun-if-changed=windows-app-manifest.xml");

    let windows = tauri_build::WindowsAttributes::new().app_manifest(MANIFEST);
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("tauri-build başarısız oldu");
}
