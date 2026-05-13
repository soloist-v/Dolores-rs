//! OS-level interrupt / kill for supervised children (graceful shutdown path).

/// Try “Ctrl-C style” interrupt: Unix `SIGINT`; Windows best-effort console Ctrl+C.
pub fn try_interrupt_child(os_pid: u32) {
    if os_pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        unsafe {
            let _ = libc::kill(os_pid as libc::pid_t, libc::SIGINT);
        }
    }
    #[cfg(windows)]
    {
        try_windows_ctrl_c(os_pid);
    }
}

/// Force-kill child (SIGKILL / TerminateProcess).
pub fn force_kill_child(os_pid: u32) {
    if os_pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        unsafe {
            let _ = libc::kill(os_pid as libc::pid_t, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        unsafe {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::{
                OpenProcess, TerminateProcess, PROCESS_TERMINATE,
            };
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, os_pid) {
                let _ = TerminateProcess(h, 1);
                let _ = CloseHandle(h);
            }
        }
    }
}

#[cfg(windows)]
fn try_windows_ctrl_c(target_pid: u32) {
    use windows::Win32::System::Console::{
        AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler, CTRL_C_EVENT,
    };

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;

    unsafe {
        let _ = FreeConsole();
        if AttachConsole(target_pid).is_err() {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            tracing::debug!(
                "AttachConsole({target_pid}) failed; skip console Ctrl+C (will use force kill after grace)"
            );
            return;
        }
        let _ = SetConsoleCtrlHandler(None, true);
        let _ = GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0);
        let _ = FreeConsole();
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
