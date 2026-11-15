use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};

pub struct Step {
    pub label: &'static str,
    pub program: &'static str,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(&'static str, OsString)>,
}

impl Step {
    pub fn new(label: &'static str, program: &'static str, cwd: &Path) -> Self {
        Self {
            label,
            program,
            args: Vec::new(),
            cwd: cwd.to_owned(),
            env: Vec::new(),
        }
    }

    pub fn args(mut self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Self {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    pub fn env(mut self, key: &'static str, value: impl AsRef<OsStr>) -> Self {
        self.env.push((key, value.as_ref().to_owned()));
        self
    }
}

pub struct Runner<'a> {
    pub container: Option<&'a str>,
    pub target_dir: &'a Path,
    pub offline: bool,
    pub dry_run: bool,
}

impl Runner<'_> {
    pub fn output(&self, step: &Step) -> Result<std::process::Output> {
        let output = self.command(step).output()
            .with_context(|| format!("Failed to start {} ({})", step.program, step.label))?;
        ensure!(output.status.success(), "{} failed: {}", step.label, String::from_utf8_lossy(&output.stderr));
        Ok(output)
    }
    fn command(&self, step: &Step) -> Command {
        let mut env = vec![("CARGO_TARGET_DIR", self.target_dir.as_os_str().to_owned())];
        if self.offline {
            env.push(("CARGO_NET_OFFLINE", OsString::from("true")));
        }
        env.extend(step.env.iter().cloned());
        let mut command = if let Some(container) = self.container {
            let mut command = Command::new("distrobox");
            command.args(["enter", "--name", container, "--no-tty", "--", "env"]);
            for (key, value) in &env {
                let mut assignment = OsString::from(key);
                assignment.push("=");
                assignment.push(value);
                command.arg(assignment);
            }
            command.arg(step.program);
            command
        } else {
            let mut command = Command::new(step.program);
            command.envs(env);
            command
        };
        command.current_dir(&step.cwd).args(&step.args);
        command
    }

    pub fn run(&self, step: &Step) -> Result<()> {
        let mut command = self.command(step);
        println!("\n==> {}\n    cwd: {}", step.label, step.cwd.display());
        // Debug formatting shows argument boundaries; this string is never passed to a shell.
        println!("    {command:?}");
        if !self.dry_run {
            let status = command
                .status()
                .with_context(|| format!("Failed to start {} ({})", step.program, step.label))?;
            ensure!(status.success(), "{} failed: {status}", step.label);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_keeps_paths_and_arguments_as_separate_values() {
        let runner = Runner {
            container: Some("dev container"),
            target_dir: Path::new("/workspace/project with spaces/target"),
            offline: true,
            dry_run: true,
        };
        let step = Step::new("build", "node", Path::new("/workspace/project with spaces"))
            .env("NO_STRIP", "1")
            .env("LDAI_RUNTIME_FILE", "/workspace/runtime with spaces")
            .args([
                "cli.js",
                "--config",
                r#"{"build":{"beforeBuildCommand":""}}"#,
            ]);
        let command = runner.command(&step);
        assert_eq!(command.get_program(), "distrobox");
        let args = command.get_args().collect::<Vec<_>>();
        assert!(args.contains(&OsStr::new("dev container")));
        assert!(args.contains(&OsStr::new(
            "CARGO_TARGET_DIR=/workspace/project with spaces/target"
        )));
        assert!(args.contains(&OsStr::new("NO_STRIP=1")));
        assert!(args.contains(&OsStr::new(
            "LDAI_RUNTIME_FILE=/workspace/runtime with spaces"
        )));
        assert_eq!(args.last().unwrap(), &step.args.last().unwrap().as_os_str());
        assert_eq!(command.get_current_dir(), Some(step.cwd.as_path()));
    }
}
