use std::process::Command;

#[test]
fn dry_run_does_not_require_build_tools_or_an_existing_container() {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "build",
            "windows",
            "--dry-run",
            "--skip-install",
            "--container",
            "container-that-does-not-exist",
        ])
        .output()
        .unwrap();
    if !cfg!(target_os = "linux") {
        // Distrobox is deliberately only supported on Linux hosts.
        assert!(!output.status.success());
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("cargo-xwin"));
    assert!(stdout.contains("makensis"));
    assert!(stdout.contains("container-that-does-not-exist"));
    assert!(stdout.contains("dry-run，未执行构建"));
    assert!(!stdout.contains("构建完成"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let dist = root.join("dist/x86_64-pc-windows-msvc/release");
    assert!(stdout.contains(&format!(
        "executable: {}",
        dist.join("dolores.exe").display()
    )));
    assert!(stdout.contains(&format!(
        "packages:   {}/",
        dist.join("bundle/nsis").display()
    )));
}

#[cfg(unix)]
#[test]
fn broken_nsis_stops_before_browser_frontend_or_rust_builds() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let fixture = tempfile::tempdir().unwrap();
    let compiler = fixture.path().join("makensis");
    fs::write(
        &compiler,
        "#!/bin/sh\nprintf '%s\\n' 'Error: reading stub zlib-x86-unicode' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["build", "windows"])
        .env("PATH", fixture.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stdout.matches("==>").count(), 1, "{stdout}");
    assert!(stdout.contains("Check NSIS compiler and default installer stub"));
    assert!(stderr.contains("Error: reading stub zlib-x86-unicode"));
    assert!(stderr.contains("sudo dnf install mingw32-nsis"));
    assert!(stderr.contains("--container"));
}

#[test]
fn invalid_build_options_fail_before_running_tools() {
    for argv in [
        vec!["build", "android", "--no-bundle"],
        vec!["build", "windows", "--bundles", "apk"],
        vec!["build", "windows", "--jobs", "0"],
        vec!["build", "windows", "--no-bundle", "--bundles", "nsis"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(&argv)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{argv:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("==>"));
    }
}

#[cfg(unix)]
#[test]
fn shell_wrappers_preserve_arguments_working_directory_and_exit_status() {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let fixture = Fixture(std::env::temp_dir().join(format!(
        "dolores-xtask-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    )));
    let checkout = fixture.0.join("checkout with spaces");
    let bin = fixture.0.join("bin");
    fs::create_dir_all(checkout.join("scripts")).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(
        &cargo,
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\"\nexit 23\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let search_path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for (script, platform) in [
        ("build-linux.sh", "linux"),
        ("build-win.sh", "windows"),
        ("build-android.sh", "android"),
    ] {
        let wrapper = checkout.join("scripts").join(script);
        fs::copy(root.join("scripts").join(script), &wrapper).unwrap();
        let output = Command::new("bash")
            .arg(wrapper)
            .args([
                "--container",
                "container with spaces",
                "literal $(touch gotcha); value",
            ])
            .env("PATH", &search_path)
            .current_dir(&fixture.0)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(23), "{script}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            [
                checkout.to_str().unwrap(),
                "xtask",
                "build",
                platform,
                "--container",
                "container with spaces",
                "literal $(touch gotcha); value",
            ]
        );
        assert!(!checkout.join("gotcha").exists());
        assert!(!fixture.0.join("gotcha").exists());
    }
}
