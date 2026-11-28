//! ConPTY'yi gerçek uygulamaya benzer koşulda (GUI alt sistemi, konsolsuz üst süreç)
//! deneyen küçük sonda. Yönetici gerektirmez; goodbyedpi.exe yerine PING.EXE çalıştırır.
//!
//! Kullanım: `cargo run --example conpty_probe -- <rapor.txt>`
//! Rapora: satırların geliş zamanları, sürecin o an yaşayıp yaşamadığı, alt sürece ya da
//! conhost'a ait görünür pencere olup olmadığı, Job Object üyeliği ve Ctrl+C'nin konsolsuz
//! üst süreçten alt sürece ulaşıp ulaşmadığı yazılır.

#![windows_subsystem = "windows"]
#![allow(dead_code)]

#[path = "../src/conpty.rs"]
mod conpty;
#[path = "../src/winapi.rs"]
mod winapi;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows_sys::Win32::System::Console::{GetStdHandle, SetConsoleCtrlHandler, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
};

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

fn console_hosts() -> HashSet<u32> {
    let me = unsafe { GetCurrentProcessId() };
    winapi::processes()
        .into_iter()
        .filter(|p| p.parent_pid == me && p.name.eq_ignore_ascii_case("conhost.exe"))
        .map(|p| p.pid)
        .collect()
}

fn main() {
    let report = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("conpty_probe.txt"));
    let mut r = String::new();
    let sys32 =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
            .join("System32");

    let parent_stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    let _ = writeln!(
        r,
        "parent stdout handle (GUI, expected null): {parent_stdout:?}"
    );

    let job = winapi::Job::new().expect("job");
    let hosts_before = console_hosts();
    let windows_before = visible_window_pids();
    let t0 = Instant::now();
    let (mut child, rx) = match conpty::spawn(
        &sys32.join("PING.EXE"),
        &["-n", "4", "127.0.0.1"],
        &sys32,
        &job,
    ) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(r, "SPAWN FAILED: {e}");
            let _ = std::fs::write(&report, r);
            return;
        }
    };
    let mut in_job: BOOL = 0;
    unsafe { IsProcessInJob(child.raw_process(), job.raw(), &mut in_job) };
    let _ = writeln!(r, "child pid {} in job: {}", child.pid(), in_job != 0);

    let mut max_new_windows: HashSet<u32> = HashSet::new();
    let mut new_hosts = HashSet::new();
    let deadline = t0 + Duration::from_secs(15);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(line) => {
                let alive = child.try_wait().ok().flatten().is_none();
                let _ = writeln!(
                    r,
                    "{:>8.3}s alive={alive} | {line}",
                    t0.elapsed().as_secs_f64()
                );
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        if new_hosts.is_empty() {
            new_hosts = console_hosts().difference(&hosts_before).copied().collect();
        }
        let mut ours = new_hosts.clone();
        ours.insert(child.pid());
        max_new_windows.extend(
            visible_window_pids()
                .difference(&windows_before)
                .filter(|p| ours.contains(p)),
        );
        if let Ok(Some(code)) = child.try_wait() {
            let _ = writeln!(r, "{:>8.3}s exited with {code}", t0.elapsed().as_secs_f64());
            break;
        }
    }
    let _ = writeln!(r, "new conhost children: {new_hosts:?}");
    let _ = writeln!(
        r,
        "visible windows owned by child/conhost: {max_new_windows:?}"
    );
    child.close_console();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) && !console_hosts().is_disjoint(&new_hosts) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = writeln!(
        r,
        "conhost gone after ClosePseudoConsole: {} ({:?})",
        console_hosts().is_disjoint(&new_hosts),
        t.elapsed()
    );

    // Ctrl+C: konsolsuz GUI üst süreçte, "Ctrl+C'yi yok say" bayrağı açıkken bile (devralınmış
    // gibi) alt sürece ulaşmalı; spawn bayrağı temizler.
    unsafe { SetConsoleCtrlHandler(None, 1) };
    match conpty::spawn(
        &sys32.join("PING.EXE"),
        &["-n", "30", "127.0.0.1"],
        &sys32,
        &job,
    ) {
        Ok((mut child, rx)) => {
            let deadline = Instant::now() + Duration::from_secs(10);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(line) if line.contains("TTL=") => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            let t = Instant::now();
            let sent = child.interrupt().is_ok();
            let exit = child
                .wait_timeout(Duration::from_millis(1500))
                .ok()
                .flatten();
            let _ = writeln!(
                r,
                "ctrl+c sent={sent}, exit={exit:?} after {:?}",
                t.elapsed()
            );
            let _ = child.kill();
        }
        Err(e) => {
            let _ = writeln!(r, "ctrl+c spawn failed: {e}");
        }
    }
    let _ = std::fs::write(&report, r);
}
