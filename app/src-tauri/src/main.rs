// Her profilde (debug dahil) GUI alt sistemi: uygulamanın yanında konsol penceresi açılmaz.
// Uygulama hiçbir yerde kendi konsoluna (AllocConsole/AttachConsole, stdout/stderr) güvenmez;
// goodbyedpi.exe kendi sözde konsolunu (ConPTY) alır, bkz. src/conpty.rs.
#![windows_subsystem = "windows"]

fn main() {
    goodbyedpi_app_lib::run();
}
