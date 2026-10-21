use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};

use crate::cli::{BuildArgs, Bundle, Platform};

pub struct Artifacts {
    binary: Option<PathBuf>,
    packages: Vec<PathBuf>,
}

impl Artifacts {
    pub fn new(
        sidecar: &Path,
        target_dir: &Path,
        args: &BuildArgs,
        target: &str,
        bundles: &[Bundle],
    ) -> Self {
        let profile = if args.debug { "debug" } else { "release" };
        let output = target_dir.join(target).join(profile);
        if args.platform == Platform::Android {
            let output = sidecar.join("src-tauri/gen/android/app/build/outputs");
            return Self {
                binary: None,
                packages: bundles
                    .iter()
                    .map(|bundle| {
                        output.join(if *bundle == Bundle::Aab {
                            "bundle"
                        } else {
                            "apk"
                        })
                    })
                    .collect(),
            };
        }
        Self {
            binary: Some(output.join(if args.platform == Platform::Windows {
                "dolores.exe"
            } else {
                "dolores"
            })),
            packages: bundles
                .iter()
                .map(|bundle| output.join("bundle").join(bundle.name()))
                .collect(),
        }
    }

    pub fn report(&self, dry_run: bool) -> Result<()> {
        if !dry_run {
            if let Some(binary) = &self.binary {
                ensure!(
                    binary.is_file(),
                    "Build completed but executable is missing: {}",
                    binary.display()
                );
            }
            for package in &self.packages {
                ensure!(
                    package.is_dir(),
                    "Build completed but package directory is missing: {}",
                    package.display()
                );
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
            println!("  executable: {}", binary.display());
        }
        for package in &self.packages {
            println!("  packages:   {}/", package.display());
        }
        Ok(())
    }
}
