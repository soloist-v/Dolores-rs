use std::path::{Path, PathBuf};

pub fn configure_working_directory() {
    let Ok(executable) = std::env::current_exe() else {
        eprintln!("[sidecar] failed to resolve the current executable path");
        return;
    };
    #[cfg(target_os = "linux")]
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    #[cfg(not(target_os = "linux"))]
    let appdir: Option<PathBuf> = None;
    let Some(directory) = working_directory(&executable, appdir.as_deref()) else {
        eprintln!(
            "[sidecar] executable has no parent directory: {}",
            executable.display()
        );
        return;
    };
    if let Err(error) = std::env::set_current_dir(&directory) {
        eprintln!(
            "[sidecar] failed to set working directory to {}: {error}",
            directory.display()
        );
    }
}

fn working_directory(executable: &Path, appdir: Option<&Path>) -> Option<PathBuf> {
    if let Some(appdir) = appdir.filter(|dir| dir.is_absolute() && executable.starts_with(dir)) {
        // linuxdeploy rewrites WebKit's helper and injected-bundle paths to be
        // relative to AppDir/usr. Changing to usr/bin makes GTK abort at startup.
        return Some(appdir.join("usr"));
    }
    // Desktop launchers can supply any cwd. Native builds resolve relative
    // paths beside the executable as before.
    executable.parent().map(Path::to_path_buf)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn appimage_keeps_webkit_helpers_relative_to_usr() {
        let appdir = Path::new("/tmp/.mount_Dolores ABC");
        let executable = appdir.join("usr/bin/dolores");
        let directory = working_directory(&executable, Some(appdir)).unwrap();
        assert_eq!(directory, appdir.join("usr"));
        assert_eq!(
            directory.join("libexec/webkit2gtk-4.1/WebKitNetworkProcess"),
            appdir.join("usr/libexec/webkit2gtk-4.1/WebKitNetworkProcess")
        );
    }

    #[test]
    fn native_builds_ignore_inherited_appimage_environment() {
        let executable = Path::new("/opt/dolores/dolores");
        for appdir in [
            None,
            Some(Path::new("/tmp/.mount_Dolores")),
            Some(Path::new(".")),
        ] {
            assert_eq!(
                working_directory(executable, appdir),
                Some(PathBuf::from("/opt/dolores"))
            );
        }
    }
}
