use super::Interpreter;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const PYTHON_ENTRY: &str =
    "import runpy,sys; p=sys.argv[1]; sys.argv=[p]; runpy.run_path(p,run_name='__main__')";

/// A prepared program is data. Process lifetime and output handling belong to the runner.
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum ScriptProgram {
    Brush,
    Lua,
    External {
        program: PathBuf,
        args: Vec<String>,
        source_on_stdin: bool,
    },
}

pub(super) trait InterpreterBackend {
    fn prepare(&self, source: &str, directory: &Path) -> Result<(PathBuf, ScriptProgram)>;
}

pub(super) struct Backend {
    pub interpreter: Interpreter,
    pub program: PathBuf,
}

impl InterpreterBackend for Backend {
    fn prepare(&self, source: &str, directory: &Path) -> Result<(PathBuf, ScriptProgram)> {
        let extension = match self.interpreter {
            Interpreter::Brush => "sh",
            Interpreter::PowerShell => "ps1",
            Interpreter::Python => "py",
            Interpreter::Lua => "lua",
            Interpreter::JavaScript => "mjs",
            Interpreter::TypeScript => "mts",
        };
        let path = directory.join(format!("script.{extension}"));
        // Windows PowerShell 5.1 needs a BOM for non-ASCII source files.
        let source = if self.interpreter == Interpreter::PowerShell {
            format!("\u{feff}{source}")
        } else {
            source.to_owned()
        };
        super::runner::write_private(&path, source.as_bytes())?;
        let path_text = path.to_string_lossy().into_owned();
        let (args, source_on_stdin) = match self.interpreter {
            Interpreter::Brush => return Ok((path, ScriptProgram::Brush)),
            Interpreter::PowerShell => {
                let mut args = vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                ];
                if cfg!(windows) {
                    args.extend(["-ExecutionPolicy".into(), "Bypass".into()]);
                }
                args.extend(["-File".into(), path_text]);
                (args, false)
            }
            // -c keeps imports relative to cwd, while runpy retains the actual
            // artifact filename in tracebacks. Script input remains EOF.
            Interpreter::Python => (
                vec!["-u".into(), "-c".into(), PYTHON_ENTRY.into(), path_text],
                false,
            ),
            Interpreter::Lua => return Ok((path, ScriptProgram::Lua)),
            Interpreter::JavaScript => (vec!["--input-type=module".into(), "-".into()], true),
            Interpreter::TypeScript => {
                // Native Node type stripping supports erasable TypeScript, not tsconfig/transpilation.
                (
                    vec!["--input-type=module-typescript".into(), "-".into()],
                    true,
                )
            }
        };
        ensure!(
            self.program.is_absolute(),
            "External interpreter must resolve to a default environment executable"
        );
        Ok((
            path,
            ScriptProgram::External {
                program: self.program.clone(),
                args,
                source_on_stdin,
            },
        ))
    }
}
