//! İnce Win32 sarmalayıcıları: Job Object ve süreç arama.
//!
//! Not: WinDivert sürücü hizmetinin durumu "çalışıyor" sinyali olarak KULLANILMAZ. Hizmet
//! ("WinDivert", WinDivert 2.x) başka bir kurulumdan yüklü kalabilir ve süreç ölünce de
//! RUNNING görünmeye devam eder; sahte "Etkin" durumuna yol açar.

use std::ffi::{c_void, OsString};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

/// KILL_ON_JOB_CLOSE işaretli Job Object. Tutamak kapanınca (uygulama çökse bile,
/// çünkü tutamağı işletim sistemi kapatır) içindeki tüm süreçler sonlandırılır.
pub struct Job(HANDLE);

// HANDLE ham işaretçi olduğu için Send/Sync otomatik gelmez; Job Object tutamakları
// iş parçacıkları arasında güvenle kullanılabilir.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> Option<Job> {
        unsafe {
            let handle = CreateJobObjectW(null(), null());
            if handle.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                CloseHandle(handle);
                return None;
            }
            Some(Job(handle))
        }
    }

    /// Süreç tutamağını job'a atar. Süreç henüz başlamadan (CREATE_SUSPENDED) çağrılmalı.
    pub fn assign_handle(&self, process: HANDLE) -> bool {
        unsafe { AssignProcessToJobObject(self.0, process) != 0 }
    }

    #[allow(dead_code)] // Testlerde kullanılır.
    pub fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Çalışan bir sürecin özeti (ToolHelp anlık görüntüsünden).
pub struct ProcessEntry {
    pub pid: u32,
    #[allow(dead_code)] // Testlerde ve örnekte (conhost tespiti) kullanılır.
    pub parent_pid: u32,
    pub name: String,
}

/// Çalışan tüm süreçleri listeler.
pub fn processes() -> Vec<ProcessEntry> {
    let mut list = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return list;
        }
        let mut entry: PROCESSENTRY32W = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            list.push(ProcessEntry {
                pid: entry.th32ProcessID,
                parent_pid: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    list
}

/// Var olan bir dosyanın yolunu, ASCII dışı karakter içeriyorsa 8.3 kısa yoluna çevirir.
/// goodbyedpi.exe yolu ANSI `fopen` ile açar; kullanıcı adında ANSI kod sayfasında karşılığı
/// olmayan karakter varsa uzun yol açılamaz. Kısa ad yoksa (birimde 8.3 kapalı) yol aynen döner.
pub fn short_path(path: &Path) -> PathBuf {
    if path.to_string_lossy().is_ascii() {
        return path.to_path_buf();
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let needed = GetShortPathNameW(wide.as_ptr(), null_mut(), 0);
        if needed == 0 {
            return path.to_path_buf();
        }
        let mut buf = vec![0u16; needed as usize];
        let len = GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), needed);
        if len == 0 || len >= needed {
            return path.to_path_buf();
        }
        PathBuf::from(OsString::from_wide(&buf[..len as usize]))
    }
}

/// Adı verilen çalışan sürecin PID'ini döndürür (büyük/küçük harf duyarsız).
pub fn find_process(exe_name: &str) -> Option<u32> {
    processes()
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(exe_name))
        .map(|p| p.pid)
}
