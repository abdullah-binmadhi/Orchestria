//! Real-time thread priority promotion helpers for audio callbacks and capture readers.
//!
//! Uses OS-native scheduling APIs without requiring elevated privileges or new crates:
//! - macOS: Mach `THREAD_TIME_CONSTRAINT_POLICY` (converting nanoseconds via `mach_timebase_info`),
//!   falling back to `QOS_CLASS_USER_INTERACTIVE`.
//! - Windows: MMCSS `"Pro Audio"` profile via `avrt.dll` (skipped on headless CI).
//! - Linux: Best-effort `setpriority(PRIO_PROCESS, 0, -10)` (safe no-op if unprivileged).

/// Promotes the calling thread to real-time audio scheduling for the requested period.
///
/// Safe to call repeatedly; any failure falls back silently so audio never panics.
pub fn promote_audio_thread_realtime(period_ms: f64) {
    let clamped_ms = period_ms.clamp(2.0, 50.0);

    #[cfg(target_os = "macos")]
    {
        promote_macos(clamped_ms);
    }

    #[cfg(target_os = "windows")]
    {
        let _ = clamped_ms;
        promote_windows();
    }

    #[cfg(target_os = "linux")]
    {
        let _ = clamped_ms;
        promote_linux();
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = clamped_ms;
    }
}

#[cfg(target_os = "macos")]
fn promote_macos(period_ms: f64) {
    #[repr(C)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    #[repr(C)]
    struct ThreadTimeConstraintPolicy {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: i32,
    }

    const THREAD_TIME_CONSTRAINT_POLICY: u32 = 2;
    const THREAD_TIME_CONSTRAINT_POLICY_COUNT: u32 = 4;
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

    extern "C" {
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
        fn mach_thread_self() -> u32;
        fn thread_policy_set(
            thread: u32,
            flavor: u32,
            policy_info: *const ThreadTimeConstraintPolicy,
            count: u32,
        ) -> i32;
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }

    unsafe {
        let mut info = MachTimebaseInfo { numer: 1, denom: 1 };
        let tb_rc = mach_timebase_info(&mut info);
        if tb_rc == 0 {
            let period_ns = (period_ms * 1_000_000.0).round() as u64;
            let numer = info.numer.max(1) as u64;
            let denom = info.denom.max(1) as u64;
            let ticks_u64 = period_ns.saturating_mul(denom) / numer;
            let period_ticks = ticks_u64.clamp(1, u32::MAX as u64) as u32;
            let computation = (period_ticks / 4).max(1);
            let constraint = (period_ticks / 2).max(computation.saturating_add(1));

            let policy = ThreadTimeConstraintPolicy {
                period: period_ticks,
                computation,
                constraint,
                preemptible: 1,
            };
            let kr = thread_policy_set(
                mach_thread_self(),
                THREAD_TIME_CONSTRAINT_POLICY,
                &policy,
                THREAD_TIME_CONSTRAINT_POLICY_COUNT,
            );
            if kr == 0 {
                return;
            }
        }
        let _ = pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
    }
}

#[cfg(target_os = "windows")]
fn promote_windows() {
    if crate::driver::windows::is_headless_windows_ci() {
        return;
    }

    #[link(name = "avrt")]
    extern "system" {
        fn AvSetMmThreadCharacteristicsW(
            task_name: *const u16,
            task_index: *mut u32,
        ) -> *mut std::ffi::c_void;
    }

    let task_name: [u16; 10] = [
        b'P' as u16, b'r' as u16, b'o' as u16, b' ' as u16, b'A' as u16,
        b'u' as u16, b'd' as u16, b'i' as u16, b'o' as u16, 0,
    ];
    let mut task_index: u32 = 0;
    unsafe {
        let _ = AvSetMmThreadCharacteristicsW(task_name.as_ptr(), &mut task_index);
    }
}

#[cfg(target_os = "linux")]
fn promote_linux() {
    extern "C" {
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }
    const PRIO_PROCESS: i32 = 0;
    unsafe {
        let _ = setpriority(PRIO_PROCESS, 0, -10);
    }
}
