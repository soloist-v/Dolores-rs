use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use crate::cli::{BuildArgs, Bundle, Platform};

pub struct Artifacts {
    target: String,
    binary: Option<Artifact>,
    runtime: Option<Artifact>,
    extensions: Vec<Artifact>,
    packages: Vec<Package>,
    profile: &'static str,
}

struct Artifact {
    source: PathBuf,
    destination: PathBuf,
}

struct Package {
    directory: Artifact,
    format: Bundle,
}

impl Artifacts {
    pub fn new(
        sidecar: &Path,
        target_dir: &Path,
        dist_dir: &Path,
        args: &BuildArgs,
        target: &str,
        bundles: &[Bundle],
    ) -> Self {
        let profile = if args.debug { "debug" } else { "release" };
        let output = target_dir.join(target).join(profile);
        let destination = dist_dir.join(target).join(profile);
        let android = args.platform == Platform::Android;
        let binary = if args.platform == Platform::Windows {
            "dolores.exe"
        } else {
            "dolores"
        };
        Self {
            target: target.to_owned(),
            runtime: (!android).then(|| Artifact {
                source: target_dir.join("bundled-runtimes").join(target).join("runtimes"),
                destination: destination.join("runtimes"),
            }),
            binary: (!android).then(|| Artifact {
                source: output.join(binary),
                destination: destination.join(binary),
            }),
            extensions: if android {
                Vec::new()
            } else {
                [
                    "dolores-browser-chrome.crx",
                    "dolores-browser-edge.crx",
                    "dolores-browser-firefox.zip",
                ]
                .into_iter()
                .map(|name| Artifact {
                    source: dist_dir
                        .join("browser-mcp")
                        .join(target)
                        .join(profile)
                        .join(name),
                    destination: destination.join(name),
                })
                .collect()
            },
            packages: bundles
                .iter()
                .map(|bundle| Package {
                    directory: Artifact {
                        source: if android {
                            sidecar
                                .join("src-tauri/gen/android/app/build/outputs")
                                .join(if *bundle == Bundle::Aab {
                                    "bundle"
                                } else {
                                    "apk"
                                })
                        } else {
                            output.join("bundle").join(bundle.name())
                        },
                        destination: destination.join("bundle").join(bundle.name()),
                    },
                    format: *bundle,
                })
                .collect(),
            profile,
        }
    }

    pub fn publish_binary(&self, dry_run: bool) -> Result<()> {
        if let Some(runtime) = &self.runtime {
            if !dry_run { crate::runtimes::publish(&runtime.source, &runtime.destination, &self.target)?; }
            println!("  runtimes: {}", runtime.destination.display());
        }
        if let Some(binary) = &self.binary
            && !dry_run
        {
            ensure!(
                binary.source.is_file(),
                "Build completed but executable is missing: {}",
                binary.source.display()
            );
            binary.copy()?;
            println!("\n可执行文件已输出：{}", binary.destination.display());
        }
        Ok(())
    }

    pub fn publish_extensions(&self, dry_run: bool) -> Result<()> {
        if !dry_run {
            for extension in &self.extensions {
                ensure!(
                    extension.source.is_file(),
                    "Browser package is missing: {}",
                    extension.source.display()
                );
            }
        }
        for extension in &self.extensions {
            if !dry_run {
                extension.copy()?;
            }
            println!("  extension: {}", extension.destination.display());
        }
        Ok(())
    }

    pub fn publish(&self, dry_run: bool) -> Result<()> {
        if !dry_run {
            // Validate all requested packages before replacing any published packages.
            let mut files = Vec::new();
            for package in &self.packages {
                let paths = package.files(self.profile)?;
                ensure!(
                    paths.iter().any(|path| package.is_package(path)),
                    "Build completed but no {} package was found in {}",
                    package.format.name(),
                    package.directory.source.display()
                );
                for path in paths {
                    let relative = path.strip_prefix(&package.directory.source)?;
                    files.push(Artifact {
                        destination: package.directory.destination.join(relative),
                        source: path,
                    });
                }
            }
            for file in &files {
                file.copy()?;
            }
        }
        println!(
            "\n{}",
            if dry_run {
                "预计输出（dry-run，未执行构建）："
            } else {
                "构建完成："
            }
        );
        if let Some(binary) = &self.binary {
            println!("  executable: {}", binary.destination.display());
        }
        for package in &self.packages {
            println!("  packages:   {}/", package.directory.destination.display());
        }
        Ok(())
    }
}

impl Artifact {
    fn copy(&self) -> Result<()> {
        let parent = self.destination.parent().expect("artifact has a parent");
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
        let temporary = tempfile::NamedTempFile::new_in(parent)?;
        fs::copy(&self.source, temporary.path())
            .with_context(|| format!("Failed to copy {}", self.source.display()))?;
        // Replacing individual files preserves application data beside the executable,
        // and lets Unix keep running a previously published executable.
        temporary
            .persist(&self.destination)
            .with_context(|| format!("Failed to publish {}", self.destination.display()))?;
        Ok(())
    }
}

impl Package {
    fn is_package(&self, path: &Path) -> bool {
        let extension = match self.format {
            Bundle::Appimage => "AppImage",
            Bundle::Deb => "deb",
            Bundle::Rpm => "rpm",
            Bundle::Nsis => "exe",
            Bundle::Msi => "msi",
            Bundle::Apk => "apk",
            Bundle::Aab => "aab",
        };
        path.extension().is_some_and(|value| value == extension)
    }

    fn files(&self, profile: &str) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        self.collect(&self.directory.source, profile, &mut files)?;
        files.sort();
        Ok(files)
    }

    fn collect(&self, directory: &Path, profile: &str, files: &mut Vec<PathBuf>) -> Result<()> {
        let entries = fs::read_dir(directory)
            .with_context(|| format!("Failed to read package directory {}", directory.display()))?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() && matches!(self.format, Bundle::Apk | Bundle::Aab) {
                // Gradle keeps different variants under apk/<flavor>/<profile> or
                // bundle/<flavor><Profile>; don't collect the other build profile.
                let other_profile = if profile == "debug" {
                    "release"
                } else {
                    "debug"
                };
                if !entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(other_profile)
                {
                    self.collect(&path, profile, files)?;
                }
            } else if kind.is_file()
                && (self.is_package(&path)
                    || (path.extension().is_some_and(|value| value == "sig")
                        && self.is_package(&path.with_extension(""))
                        && path.with_extension("").is_file()))
            {
                files.push(path);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::{
        build::Plan,
        cli::{Cli, Task},
    };

    const LINUX: &str = "x86_64-unknown-linux-gnu";

    fn artifacts(root: &Path, argv: &[&str]) -> Artifacts {
        let Task::Build(args) =
            Cli::parse_from(["xtask", "build"].into_iter().chain(argv.iter().copied())).task
        else {
            unreachable!()
        };
        let artifacts = Plan::new(root, &args, LINUX).unwrap().artifacts;
        if let Some(runtime) = &artifacts.runtime && !args.dry_run {
            crate::runtimes::test_bundle(&runtime.source, &artifacts.target);
        }
        artifacts
    }

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn publishes_executable_packages_and_signatures_without_intermediate_files() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("target").join(LINUX).join("release");
        let dist = workspace.path().join("dist").join(LINUX).join("release");
        write(&source.join("dolores"), "executable");
        write(
            &source.join("bundle/appimage/Dolores_0.1.0.AppImage"),
            "package",
        );
        write(
            &source.join("bundle/appimage/Dolores_0.1.0.AppImage.sig"),
            "signature",
        );
        write(&source.join("bundle/appimage/build.log"), "intermediate");
        write(
            &source.join("bundle/appimage/Dolores.AppDir/stray.AppImage"),
            "intermediate",
        );
        write(&dist.join("data/session.db"), "user data");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in ["dolores", "bundle/appimage/Dolores_0.1.0.AppImage"] {
                fs::set_permissions(source.join(path), fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        let artifacts = artifacts(workspace.path(), &["linux"]);
        artifacts.publish_binary(false).unwrap();
        artifacts.publish(false).unwrap();
        assert_eq!(
            fs::read_to_string(dist.join("dolores")).unwrap(),
            "executable"
        );
        assert_eq!(
            fs::read_to_string(dist.join("bundle/appimage/Dolores_0.1.0.AppImage")).unwrap(),
            "package"
        );
        assert_eq!(
            fs::read_to_string(dist.join("bundle/appimage/Dolores_0.1.0.AppImage.sig")).unwrap(),
            "signature"
        );
        assert_eq!(
            fs::read_dir(dist.join("bundle/appimage")).unwrap().count(),
            2
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in ["dolores", "bundle/appimage/Dolores_0.1.0.AppImage"] {
                assert_eq!(
                    fs::metadata(dist.join(path)).unwrap().permissions().mode() & 0o777,
                    0o755
                );
            }
        }

        write(&source.join("dolores"), "updated executable");
        artifacts.publish_binary(false).unwrap();
        artifacts.publish(false).unwrap();
        assert_eq!(
            fs::read_to_string(dist.join("dolores")).unwrap(),
            "updated executable"
        );
        assert_eq!(
            fs::read_to_string(dist.join("data/session.db")).unwrap(),
            "user data"
        );
        assert_eq!(
            fs::read_to_string(source.join("dolores")).unwrap(),
            "updated executable"
        );
    }

    #[test]
    fn missing_packages_preserve_previous_packages_and_keep_the_compiled_executable() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("target").join(LINUX).join("release");
        let dist = workspace.path().join("dist").join(LINUX).join("release");
        let artifacts = artifacts(workspace.path(), &["linux", "--bundles", "appimage,deb"]);
        write(&dist.join("dolores"), "previous executable");
        assert!(artifacts.publish_binary(false).is_err());
        write(&source.join("dolores"), "new executable");
        artifacts.publish_binary(false).unwrap();
        write(
            &source.join("bundle/appimage/Dolores.AppImage"),
            "new package",
        );
        assert!(artifacts.publish(false).is_err());
        write(
            &source.join("bundle/deb/orphan.deb.sig"),
            "signature without a package",
        );
        assert!(artifacts.publish(false).is_err());
        assert_eq!(
            fs::read_to_string(dist.join("dolores")).unwrap(),
            "new executable"
        );
        assert!(!dist.join("bundle").exists());
    }

    #[test]
    fn desktop_formats_and_targets_publish_to_separate_profile_directories() {
        let workspace = tempfile::tempdir().unwrap();
        for (platform, target, binary, format, package, debug) in [
            ("linux", LINUX, "dolores", "deb", "Dolores.deb", false),
            ("linux", LINUX, "dolores", "rpm", "Dolores.rpm", true),
            (
                "windows",
                "x86_64-pc-windows-msvc",
                "dolores.exe",
                "nsis",
                "Dolores-setup.exe",
                false,
            ),
            (
                "windows",
                "aarch64-pc-windows-msvc",
                "dolores.exe",
                "msi",
                "Dolores.msi",
                true,
            ),
        ] {
            let profile = if debug { "debug" } else { "release" };
            let source = workspace.path().join("target").join(target).join(profile);
            let dist = workspace.path().join("dist").join(target).join(profile);
            write(&source.join(binary), target);
            write(&source.join("bundle").join(format).join(package), package);
            let mut argv = vec![platform, "--target", target, "--bundles", format];
            if debug {
                argv.push("--debug");
            }
            let Task::Build(args) =
                Cli::parse_from(["xtask", "build"].into_iter().chain(argv)).task
            else {
                unreachable!()
            };
            let host = if platform == "windows" { target } else { LINUX };
            let artifacts = Plan::new(workspace.path(), &args, host).unwrap().artifacts;
            if let Some(runtime) = &artifacts.runtime { crate::runtimes::test_bundle(&runtime.source, target); }
            artifacts.publish_binary(false).unwrap();
            artifacts.publish(false).unwrap();
            assert_eq!(fs::read_to_string(dist.join(binary)).unwrap(), target);
            assert_eq!(
                fs::read_to_string(dist.join("bundle").join(format).join(package)).unwrap(),
                package
            );
        }
    }

    #[test]
    fn no_bundle_publishes_the_executable_and_browser_packages() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace
            .path()
            .join("target")
            .join(LINUX)
            .join("debug/dolores");
        write(&source, "executable");
        let artifacts = artifacts(workspace.path(), &["linux", "--no-bundle", "--debug"]);
        for extension in &artifacts.extensions {
            write(&extension.source, "extension package");
        }
        artifacts.publish_binary(false).unwrap();
        artifacts.publish_extensions(false).unwrap();
        artifacts.publish(false).unwrap();
        let dist = workspace.path().join("dist").join(LINUX).join("debug");
        assert_eq!(
            fs::read_to_string(dist.join("dolores")).unwrap(),
            "executable"
        );
        assert_eq!(fs::read_dir(&dist).unwrap().count(), 5);
        assert!(dist.join("runtimes/manifest.json").is_file());
    }

    #[test]
    fn android_packages_preserve_nested_paths_and_exclude_the_other_profile() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace
            .path()
            .join("apps/sidecar/src-tauri/gen/android/app/build/outputs");
        write(
            &source.join("apk/universal/release/app-universal-release.apk"),
            "release apk",
        );
        write(
            &source.join("apk/universal/debug/app-universal-debug.apk"),
            "debug apk",
        );
        write(
            &source.join("apk/universal/release/output-metadata.json"),
            "metadata",
        );
        write(
            &source.join("bundle/universalRelease/app-universal-release.aab"),
            "release aab",
        );
        write(
            &source.join("bundle/universalDebug/app-universal-debug.aab"),
            "debug aab",
        );
        let release = artifacts(workspace.path(), &["android", "--bundles", "apk,aab"]);
        release.publish(false).unwrap();
        let dist = workspace
            .path()
            .join("dist/aarch64-linux-android/release/bundle");
        assert_eq!(
            fs::read_to_string(dist.join("apk/universal/release/app-universal-release.apk"))
                .unwrap(),
            "release apk"
        );
        assert_eq!(
            fs::read_to_string(dist.join("aab/universalRelease/app-universal-release.aab"))
                .unwrap(),
            "release aab"
        );
        assert!(!dist.join("apk/universal/debug").exists());
        assert!(!dist.join("aab/universalDebug").exists());
        assert!(
            !dist
                .join("apk/universal/release/output-metadata.json")
                .exists()
        );
    }

    #[test]
    fn dry_run_does_not_create_output_directories_or_require_artifacts() {
        let workspace = tempfile::tempdir().unwrap();
        for platform in ["linux", "windows", "android"] {
            let artifacts = artifacts(workspace.path(), &[platform, "--dry-run"]);
            artifacts.publish_binary(true).unwrap();
            artifacts.publish_extensions(true).unwrap();
            artifacts.publish(true).unwrap();
        }
        assert_eq!(fs::read_dir(workspace.path()).unwrap().count(), 0);
    }
}
