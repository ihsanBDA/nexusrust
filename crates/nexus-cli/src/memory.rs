//! Resident set size of this process, for the memory-pressure sleeper.
//!
//! Linux reads `/proc/self/status`, macOS asks `ps`, Windows calls
//! `GetProcessMemoryInfo`. The Windows call is the only `unsafe` code in the
//! workspace: it goes through `windows-sys` with a correctly sized
//! `PROCESS_MEMORY_COUNTERS` and is confined to this module.

/// Resident set size in MiB, or `None` when the platform read failed.
#[must_use]
pub fn memory_pressure_mb() -> Option<u32> {
    platform_rss_kib().map(|kib| u32::try_from(kib / 1024).unwrap_or(u32::MAX))
}

#[cfg(target_os = "linux")]
fn platform_rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(target_os = "macos")]
fn platform_rss_kib() -> Option<u64> {
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

#[cfg(target_os = "windows")]
fn platform_rss_kib() -> Option<u64> {
    windows_rss_bytes().map(|bytes| bytes / 1024)
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn windows_rss_bytes() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
    };
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that needs no
    // closing; `counters` is a live, correctly sized struct whose `cb` field
    // tells the API how much memory it may write.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok == 0 {
        return None;
    }
    Some(counters.WorkingSetSize as u64)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn platform_rss_kib() -> Option<u64> {
    None
}
