//! A worker and all its descendants share the host's execution lifetime.
use anyhow::Result;
use tokio::process::{Child, Command};

pub fn configure(command: &mut Command) {
    command.kill_on_drop(true);
    #[cfg(unix)]
    {
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id();
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent as libc::pid_t {
                        return Err(std::io::Error::other("Execution host exited"));
                    }
                    Ok(())
                });
            }
        }
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
}

pub struct ProcessTree {
    #[cfg(unix)]
    pid: i32,
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

// The job handle is owned, never shared with a worker, and closed exactly once.
#[cfg(windows)]
unsafe impl Send for ProcessTree {}

impl ProcessTree {
    pub fn attach(child: &Child) -> Result<Self> {
        let pid = child
            .id()
            .ok_or_else(|| anyhow::anyhow!("Execution worker already exited"))?;
        #[cfg(unix)]
        {
            Ok(Self { pid: pid as i32 })
        }
        #[cfg(windows)]
        unsafe {
            use windows::Win32::{
                Foundation::CloseHandle,
                System::{JobObjects::*, Threading::*},
            };
            let handle = CreateJobObjectW(None, None)?;
            let result = (|| -> Result<()> {
                let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
                    BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                        LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of_val(&info) as u32,
                )?;
                let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)?;
                let assigned = AssignProcessToJobObject(handle, process);
                let _ = CloseHandle(process);
                assigned?;
                Ok(())
            })();
            if let Err(error) = result {
                let _ = CloseHandle(handle);
                return Err(error);
            }
            Ok(Self { handle })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = pid;
            Ok(Self {})
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::kill(-self.pid, libc::SIGKILL);
        }
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

pub fn inherit_host_lock(command: &mut Command, lock: &std::fs::File) {
    command.env(
        "DOLORES_INSTALLER_PARENT_PID",
        std::process::id().to_string(),
    );
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let descriptor = lock.as_raw_fd();
        command.env("DOLORES_INSTALLER_LOCK_FD", descriptor.to_string());
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(descriptor, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = lock;
}

pub fn prepare_worker() -> Result<Option<std::fs::File>> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        let parent: u32 = std::env::var("DOLORES_INSTALLER_PARENT_PID")?.parse()?;
        let descriptor: i32 = std::env::var("DOLORES_INSTALLER_LOCK_FD")?.parse()?;
        unsafe {
            anyhow::ensure!(
                descriptor >= 3 && libc::fcntl(descriptor, libc::F_GETFD) >= 0,
                "Invalid inherited host lease"
            );
            anyhow::ensure!(
                libc::getpgrp() == libc::getpid(),
                "Worker requires its own process group"
            );
            // Keep the lease in the worker, but do not leak it into external commands.
            if libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        let lease = unsafe { std::fs::File::from_raw_fd(descriptor) };
        watch_parent(parent);
        Ok(Some(lease))
    }
    #[cfg(not(unix))]
    {
        Ok(None)
    }
}

pub fn prepare_script_worker() -> Result<()> {
    #[cfg(unix)]
    {
        let parent = std::env::var("DOLORES_SCRIPT_PARENT_PID")?.parse()?;
        anyhow::ensure!(
            unsafe { libc::getpgrp() == libc::getpid() },
            "Worker requires its own process group"
        );
        watch_parent(parent);
    }
    Ok(())
}

#[cfg(unix)]
fn watch_parent(parent: u32) {
    install_parent_death_handler();
    std::thread::spawn(move || {
        loop {
            if unsafe { libc::getppid() } != parent as libc::pid_t {
                unsafe {
                    libc::kill(0, libc::SIGKILL);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
}

#[cfg(unix)]
fn install_parent_death_handler() {
    #[cfg(target_os = "linux")]
    unsafe {
        // A host crash must also stop descendants, not just the interpreter.
        extern "C" fn terminate_group(_: libc::c_int) {
            unsafe {
                libc::kill(0, libc::SIGKILL);
            }
        }
        libc::signal(
            libc::SIGTERM,
            terminate_group as *const () as libc::sighandler_t,
        );
    }
}
