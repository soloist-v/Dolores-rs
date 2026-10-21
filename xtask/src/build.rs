use std::path::{Path, PathBuf};

use anyhow::{Result, bail, ensure};

use crate::{
    artifacts::Artifacts,
    cli::{BuildArgs, Bundle, Platform},
    process::{Runner, Step},
};

// Keep the regular Tauri build hooks usable outside xtask, but build the frontend only once here.
const BUILD_CONFIG: &str = r#"{"build":{"beforeBuildCommand":""}}"#;
const TAURI_CLI: &str = "node_modules/@tauri-apps/cli/tauri.js";

pub struct Plan {
    pub steps: Vec<Step>,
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
            if args.no_bundle {
                build.args(["--no-bundle"])
            } else {
                build
                    .args(["--bundles"])
                    .args(bundles.iter().map(|bundle| bundle.name()))
            }
        };
        build = build.args(["--ci", "--config", BUILD_CONFIG]);
        if args.debug {
            build = build.args(["--debug"]);
        }
        if let Some(jobs) = args.jobs {
            build = build.args(["--", "--jobs", &jobs.to_string()]);
        }
        steps.push(build);
        let artifacts = Artifacts::new(&sidecar, &target_dir, args, target, &bundles);
        Ok(Self {
            steps,
            target_dir,
            artifacts,
        })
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
    for step in &plan.steps {
        runner.run(step)?;
    }
    plan.artifacts.report(args.dry_run)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::cli::{Cli, Task};

    fn args(argv: &[&str]) -> BuildArgs {
        let Task::Build(args) =
            Cli::parse_from(["xtask", "build"].into_iter().chain(argv.iter().copied())).task;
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
        assert!(build_args(&cross).contains(&"nsis".to_owned()));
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
        assert!(build_args(&plan).contains(&BUILD_CONFIG.to_owned()));
        assert!(build_args(&plan).contains(&"--no-bundle".to_owned()));
        assert!(build_args(&plan).contains(&"--debug".to_owned()));
        assert!(build_args(&plan).ends_with(&[
            "--".to_owned(),
            "--jobs".to_owned(),
            "2".to_owned()
        ]));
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
    }

    #[test]
    fn missing_android_project_stops_before_any_build_commands() {
        let error =
            preflight(Path::new("/nonexistent-workspace"), &args(&["android"])).unwrap_err();
        assert!(error.to_string().contains("Android 应用适配尚未完成"));
    }
}
