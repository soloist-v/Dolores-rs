use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::{
    artifacts::Artifacts,
    cli::{BrowserArgs, BuildArgs, Bundle, Platform},
    process::{Runner, Step},
};

// Keep the regular Tauri build hooks usable outside xtask, but build the frontend only once here.
const BUILD_CONFIG: &str = r#"{"build":{"beforeBuildCommand":""}}"#;
const TAURI_CLI: &str = "node_modules/@tauri-apps/cli/tauri.js";

pub struct Plan {
    runtime_target: Option<String>,
    pub nsis_check: Option<Step>,
    pub browser: Option<BrowserArgs>,
    pub steps: Vec<Step>,
    pub bundle: Option<Step>,
    pub target_dir: PathBuf,
    pub artifacts: Artifacts,
}

impl Plan {
    pub fn new(root: &Path, args: &BuildArgs, host: &str) -> Result<Self> {
        let target = args.target.as_deref().unwrap_or(match args.platform {
            Platform::Linux if host.contains("-linux-") => host,
            Platform::Linux => "x86_64-unknown-linux-gnu",
            Platform::Windows if host.ends_with("-windows-msvc") => host,
            Platform::Windows => "x86_64-pc-windows-msvc",
            Platform::Android => "aarch64-linux-android",
        });
        let cross_windows = args.platform == Platform::Windows && !host.contains("-windows-");
        ensure!(
            args.container.is_none() || host.contains("-linux-"),
            "--container requires a Linux host with Distrobox"
        );
        if args.platform == Platform::Linux {
            ensure!(
                host.contains("-linux-"),
                "Linux builds require a Linux host (or a Linux CI runner)"
            );
            ensure!(
                target == host,
                "Linux cross-compilation is not configured; build on {target} natively"
            );
        }
        let android_target = match (args.platform, target) {
            (Platform::Linux, target) if target.contains("-linux-") => None,
            (Platform::Windows, target) if target.ends_with("-pc-windows-msvc") => None,
            (Platform::Android, "aarch64-linux-android") => Some("aarch64"),
            (Platform::Android, "armv7-linux-androideabi") => Some("armv7"),
            (Platform::Android, "i686-linux-android") => Some("i686"),
            (Platform::Android, "x86_64-linux-android") => Some("x86_64"),
            _ => bail!("Target {target} does not match {:?}", args.platform),
        };
        ensure!(
            !(args.no_bundle && args.platform == Platform::Android),
            "Android builds produce APK/AAB packages; --no-bundle is desktop-only"
        );
        let bundles = if args.no_bundle {
            Vec::new()
        } else if args.bundles.is_empty() {
            vec![match args.platform {
                Platform::Linux => Bundle::Appimage,
                Platform::Windows => Bundle::Nsis,
                Platform::Android => Bundle::Apk,
            }]
        } else {
            args.bundles.clone()
        };
        for bundle in &bundles {
            let valid = matches!(
                (args.platform, bundle),
                (
                    Platform::Linux,
                    Bundle::Appimage | Bundle::Deb | Bundle::Rpm
                ) | (Platform::Windows, Bundle::Nsis | Bundle::Msi)
                    | (Platform::Android, Bundle::Apk | Bundle::Aab)
            );
            ensure!(
                valid,
                "Package {} does not match {:?}",
                bundle.name(),
                args.platform
            );
            ensure!(
                !(cross_windows && *bundle == Bundle::Msi),
                "MSI packaging requires Windows; use --bundles nsis for cross-compilation"
            );
        }

        let sidecar = root.join("apps/sidecar");
        // makensis initializes its default stub even for -VERSION. A compiler
        // executable alone (e.g. Fedora's mingw-nsis-base) is not sufficient.
        let nsis_check = (cross_windows && bundles.contains(&Bundle::Nsis)).then(|| {
            Step::new(
                "Check NSIS compiler and default installer stub",
                "makensis",
                &sidecar,
            )
            .args(["-VERSION"])
        });
        let target_dir = root.join("target");
        let npm = if host.contains("-windows-") {
            "npm.cmd"
        } else {
            "npm"
        };
        let mut steps = Vec::new();
        if cross_windows {
            steps.push(
                Step::new(
                    "Check cargo-xwin (cargo install --locked cargo-xwin)",
                    "cargo-xwin",
                    &sidecar,
                )
                .args(["--version"]),
            );
        }
        if !args.skip_install {
            let mut install =
                Step::new("Install locked frontend dependencies", npm, &sidecar).args(["ci"]);
            if args.offline {
                install = install.args(["--offline"]);
            }
            steps.push(install);
        }
        if !args.skip_frontend {
            steps.push(
                Step::new("Check and build the frontend", npm, &sidecar).args(["run", "build"]),
            );
        }
        let mut build = Step::new("Build Sidecar with Tauri", "node", &sidecar).args([TAURI_CLI]);
        build = if let Some(android_target) = android_target {
            build = build.args(["android", "build", "--target", android_target]);
            for bundle in &bundles {
                build = build.args([format!("--{}", bundle.name())]);
            }
            build
        } else {
            build = build.args(["build", "--target", target]);
            if cross_windows {
                build = build.args(["--runner", "cargo-xwin"]);
            }
            build.args(["--no-bundle"])
        };
        build = build.args(["--ci", "--config", BUILD_CONFIG]);
        if args.debug {
            build = build.args(["--debug"]);
        }
        if let Some(jobs) = args.jobs {
            build = build.args(["--", "--jobs", &jobs.to_string()]);
        }
        steps.push(build);
        let bundle = if android_target.is_none() && !bundles.is_empty() {
            let resource_config = serde_json::json!({"build":{"beforeBuildCommand":""}, "bundle":{"resources":{
                crate::runtimes::directory(root, target).to_string_lossy().to_string(): "runtimes/"
            }}}).to_string();
            let mut bundle = Step::new("Package Sidecar with Tauri", "node", &sidecar)
                .args([TAURI_CLI, "bundle", "--target", target, "--bundles"])
                .args(bundles.iter().map(|bundle| bundle.name()))
                .args(["--ci", "--config", &resource_config]);
            if args.debug {
                bundle = bundle.args(["--debug"]);
            }
            if bundles.contains(&Bundle::Appimage) {
                // linuxdeploy's bundled strip cannot read modern ELF .relr.dyn sections.
                bundle = bundle.env("NO_STRIP", "1");
                let architecture = target
                    .split('-')
                    .next()
                    .expect("target has an architecture");
                let runtime = target_dir.join(format!("appimage-runtime-{architecture}"));
                if let Some(runtime) = std::env::var_os("LDAI_RUNTIME_FILE") {
                    bundle = bundle.env("LDAI_RUNTIME_FILE", runtime);
                } else if runtime.is_file() {
                    bundle = bundle.env("LDAI_RUNTIME_FILE", runtime);
                }
            }
            Some(bundle)
        } else {
            None
        };
        let artifacts = Artifacts::new(
            &sidecar,
            &target_dir,
            &root.join("dist"),
            args,
            target,
            &bundles,
        );
        Ok(Self {
            runtime_target: android_target.is_none().then(|| target.to_owned()),
            nsis_check,
            browser: android_target.is_none().then(|| BrowserArgs {
                target: Some(target.to_owned()),
                debug: args.debug,
                offline: args.offline,
                skip_install: args.skip_install,
                dry_run: args.dry_run,
                container: args.container.clone(),
                jobs: args.jobs,
            }),
            steps,
            bundle,
            target_dir,
            artifacts,
        })
    }

    fn execute(&self, dry_run: bool, mut run: impl FnMut(&Step) -> Result<()>) -> Result<()> {
        for step in &self.steps {
            run(step)?;
        }
        // Only publish after a successful compile, so a stale target binary is never
        // mistaken for a successful build. Packaging may then fail independently.
        self.artifacts.publish_binary(dry_run)?;
        self.artifacts.publish_extensions(dry_run)?;
        if let Some(bundle) = &self.bundle {
            run(bundle).context("安装包打包失败；已编译的可执行文件已输出到上述 dist 路径")?;
        }
        self.artifacts.publish(dry_run)
    }
}

fn preflight(root: &Path, args: &BuildArgs) -> Result<()> {
    let sidecar = root.join("apps/sidecar");
    if args.platform == Platform::Android {
        ensure!(
            sidecar.join("src-tauri/gen/android/gradlew").is_file(),
            "Android 应用适配尚未完成，当前未生成 Android 工程。\n\
             请先适配移动入口和桌面专属能力，再在 apps/sidecar 执行 npm run tauri -- android init。\n\
             本次仅提供 xtask/脚本入口；可用 --dry-run 检查未来的构建命令。"
        );
    }
    if args.skip_install {
        ensure!(
            sidecar.join(TAURI_CLI).is_file(),
            "Missing frontend dependencies; remove --skip-install or run npm ci in apps/sidecar"
        );
    }
    if args.skip_frontend {
        ensure!(
            sidecar.join("dist/index.html").is_file(),
            "Missing frontend assets; remove --skip-frontend or run npm run build in apps/sidecar"
        );
    }
    Ok(())
}

pub fn run(root: &Path, args: &BuildArgs, host: &str) -> Result<()> {
    let plan = Plan::new(root, args, host)?;
    if args.platform == Platform::Android {
        println!("Android 构建入口已准备；Sidecar 的移动应用适配需单独完成。");
    }
    if !args.dry_run {
        preflight(root, args)?;
    }
    let runner = Runner {
        container: args.container.as_deref(),
        target_dir: &plan.target_dir,
        offline: args.offline,
        dry_run: args.dry_run,
    };
    if let Some(check) = &plan.nsis_check {
        runner.run(check).context(
            "NSIS 编译器或默认安装器 stub 不可用。\n\
             Fedora 请在实际构建环境内执行 sudo dnf install mingw32-nsis；\n\
             仅安装 mingw-nsis-base 不包含所需的 x86 Unicode stubs/plugins。\n\
             使用 --container 时请安装到该容器内；使用自定义 NSIS 时请检查 PATH 和 NSISDIR。\n\
             本次尚未执行浏览器扩展、前端或 Sidecar 编译。",
        )?;
    }
    // Keep the selected cache immutable until the bundler has copied every file.
    let mut _runtime_lease = None;
    if let Some(browser) = &plan.browser {
        if let Some(target) = &plan.runtime_target {
            let source = crate::runtimes::prepare(root, target, &runner, false)?;
            if !args.dry_run {
                let lock=std::fs::OpenOptions::new().read(true).write(true)
                    .open(source.parent().unwrap().join("prepare.lock"))?;
                lock.lock()?;
                crate::runtimes::verify(&source,target)?;
                _runtime_lease=Some(lock);
                // Direct execution from Cargo output should work too.
                crate::runtimes::publish(&source, &root.join("target").join(target)
                    .join(if args.debug {"debug"} else {"release"}).join("runtimes"), target)?;
            }
        }
        crate::browser::run(root, browser, host)?;
    }
    plan.execute(args.dry_run, |step| runner.run(step))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::{Cli, Task};

    fn args(argv: &[&str]) -> BuildArgs {
        let Task::Build(args) =
            Cli::parse_from(["xtask", "build"].into_iter().chain(argv.iter().copied())).task
        else {
            unreachable!()
        };
        args
    }

    fn build_args(plan: &Plan) -> Vec<String> {
        plan.steps
            .last()
            .unwrap()
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn windows_cross_build_uses_xwin_and_nsis_but_native_build_uses_cargo() {
        let args = args(&["windows"]);
        let cross = Plan::new(Path::new("/workspace"), &args, "x86_64-unknown-linux-gnu").unwrap();
        let native = Plan::new(Path::new("/workspace"), &args, "aarch64-pc-windows-msvc").unwrap();
        assert!(
            build_args(&cross)
                .windows(2)
                .any(|pair| pair == ["--runner", "cargo-xwin"])
        );
        assert!(build_args(&cross).contains(&"--no-bundle".to_owned()));
        let bundle = cross.bundle.as_ref().unwrap();
        assert!(cross.nsis_check.is_some());
        assert!(native.nsis_check.is_none());
        assert!(bundle.args.iter().any(|arg| arg == "nsis"));
        assert!(!bundle.args.iter().any(|arg| arg == "--runner"));
        assert!(!bundle.args.iter().any(|arg| arg == "--jobs"));
        assert!(!build_args(&native).contains(&"--runner".to_owned()));
        assert!(build_args(&native).contains(&"aarch64-pc-windows-msvc".to_owned()));
    }

    #[test]
    fn rejects_mismatched_packages_targets_and_unsupported_msi_cross_builds() {
        for argv in [
            vec!["windows", "--bundles", "msi"],
            vec!["windows", "--target", "x86_64-unknown-linux-gnu"],
            vec!["linux", "--bundles", "nsis"],
            vec!["linux", "--target", "aarch64-unknown-linux-gnu"],
            vec!["android", "--no-bundle"],
            vec!["android", "--target", "wrong-target"],
        ] {
            assert!(
                Plan::new(
                    Path::new("/workspace"),
                    &args(&argv),
                    "x86_64-unknown-linux-gnu"
                )
                .is_err(),
                "{argv:?}"
            );
        }
    }

    #[test]
    fn reuse_flags_skip_steps_and_tauri_does_not_rebuild_frontend() {
        let args = args(&[
            "linux",
            "--skip-install",
            "--skip-frontend",
            "--no-bundle",
            "--debug",
            "--jobs",
            "2",
        ]);
        let plan = Plan::new(Path::new("/workspace"), &args, "x86_64-unknown-linux-gnu").unwrap();
        assert_eq!(plan.steps.len(), 1);
        assert!(plan.bundle.is_none());
        assert!(plan.nsis_check.is_none());
        assert!(build_args(&plan).contains(&BUILD_CONFIG.to_owned()));
        assert!(build_args(&plan).contains(&"--no-bundle".to_owned()));
        assert!(build_args(&plan).contains(&"--debug".to_owned()));
        assert!(build_args(&plan).ends_with(&[
            "--".to_owned(),
            "--jobs".to_owned(),
            "2".to_owned()
        ]));
        let browser = plan.browser.as_ref().unwrap();
        assert_eq!(browser.target.as_deref(), Some("x86_64-unknown-linux-gnu"));
        assert!(browser.debug && browser.skip_install);
        assert_eq!(browser.jobs, Some(2));
    }

    #[test]
    fn android_uses_tauri_abi_names_and_requested_package_flags() {
        let args = args(&[
            "android",
            "--target",
            "armv7-linux-androideabi",
            "--bundles",
            "apk,aab",
        ]);
        let plan = Plan::new(Path::new("/workspace"), &args, "x86_64-unknown-linux-gnu").unwrap();
        let build_args = build_args(&plan);
        assert!(
            build_args
                .windows(2)
                .any(|pair| pair == ["--target", "armv7"])
        );
        assert!(build_args.contains(&"--apk".to_owned()));
        assert!(build_args.contains(&"--aab".to_owned()));
        assert!(plan.bundle.is_none());
        assert!(plan.browser.is_none());
    }

    #[test]
    fn missing_android_project_stops_before_any_build_commands() {
        let error =
            preflight(Path::new("/nonexistent-workspace"), &args(&["android"])).unwrap_err();
        assert!(error.to_string().contains("Android 应用适配尚未完成"));
    }

    #[test]
    fn appimage_environment_is_scoped_to_packaging_and_reuses_a_cached_runtime() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join("target")).unwrap();
        let runtime = workspace.path().join("target/appimage-runtime-x86_64");
        std::fs::write(&runtime, "cached runtime").unwrap();
        for (argv, appimage) in [
            (vec!["linux"], true),
            (vec!["linux", "--bundles", "deb"], false),
            (vec!["windows"], false),
        ] {
            let plan =
                Plan::new(workspace.path(), &args(&argv), "x86_64-unknown-linux-gnu").unwrap();
            assert!(plan.steps.iter().all(|step| step.env.is_empty()));
            let bundle = plan.bundle.as_ref().unwrap();
            assert_eq!(
                bundle
                    .env
                    .iter()
                    .any(|(key, value)| *key == "NO_STRIP" && value == "1"),
                appimage
            );
            if appimage && std::env::var_os("LDAI_RUNTIME_FILE").is_none() {
                assert!(bundle.env.iter().any(
                    |(key, value)| *key == "LDAI_RUNTIME_FILE" && value == runtime.as_os_str()
                ));
            }
            if !appimage {
                assert!(bundle.env.is_empty());
            }
        }
    }

    #[test]
    fn compile_failure_never_publishes_a_stale_target_executable() {
        let workspace = tempfile::tempdir().unwrap();
        let relative = "x86_64-unknown-linux-gnu/release/dolores";
        let source = workspace.path().join("target").join(relative);
        let dist = workspace.path().join("dist").join(relative);
        for (path, contents) in [(&source, "stale target"), (&dist, "previous release")] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        let plan = Plan::new(
            workspace.path(),
            &args(&["linux", "--skip-install", "--skip-frontend"]),
            "x86_64-unknown-linux-gnu",
        )
        .unwrap();
        let mut calls = 0;
        let result = plan.execute(false, |_| {
            calls += 1;
            bail!("simulated compile failure")
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
        assert_eq!(std::fs::read_to_string(dist).unwrap(), "previous release");
    }

    #[test]
    fn executable_is_published_before_packaging_and_kept_when_packaging_fails() {
        for fails in [false, true] {
            let workspace = tempfile::tempdir().unwrap();
            let source = workspace
                .path()
                .join("target/x86_64-unknown-linux-gnu/release");
            let dist = workspace
                .path()
                .join("dist/x86_64-unknown-linux-gnu/release");
            let package = "bundle/appimage/Dolores.AppImage";
            let plan = Plan::new(
                workspace.path(),
                &args(&["linux", "--skip-install", "--skip-frontend"]),
                "x86_64-unknown-linux-gnu",
            )
            .unwrap();
            let mut calls = 0;
            let result = plan.execute(false, |_| {
                calls += 1;
                if calls == 1 {
                    std::fs::create_dir_all(&source).unwrap();
                    std::fs::write(source.join("dolores"), "compiled executable").unwrap();
                    let runtimes = workspace.path().join("target/bundled-runtimes/x86_64-unknown-linux-gnu/runtimes");
                    crate::runtimes::test_bundle(&runtimes, "x86_64-unknown-linux-gnu");
                    let browser = workspace
                        .path()
                        .join("dist/browser-mcp/x86_64-unknown-linux-gnu/release");
                    std::fs::create_dir_all(&browser).unwrap();
                    for name in ["chrome.crx", "edge.crx", "firefox.zip"] {
                        std::fs::write(
                            browser.join(format!("dolores-browser-{name}")),
                            "extension",
                        )
                        .unwrap();
                    }
                } else {
                    assert_eq!(
                        std::fs::read_to_string(dist.join("dolores")).unwrap(),
                        "compiled executable"
                    );
                    std::fs::write(source.join("dolores"), "patched by bundler").unwrap();
                    std::fs::create_dir_all(source.join("bundle/appimage")).unwrap();
                    std::fs::write(source.join(package), "package bytes").unwrap();
                    if fails {
                        bail!("simulated packaging failure");
                    }
                }
                Ok(())
            });
            assert_eq!(result.is_err(), fails);
            assert_eq!(calls, 2);
            assert_eq!(
                std::fs::read_to_string(dist.join("dolores")).unwrap(),
                "compiled executable"
            );
            assert_eq!(dist.join(package).exists(), !fails);
            if let Err(error) = result {
                assert!(error.to_string().contains("已编译的可执行文件已输出"));
            }
        }
    }
}
