use super::runtime::PfsToolRuntime;
use super::screen::{lines_arg, screen_value};
use super::tail::{tail_args, tail_file};
use anyhow::{anyhow, bail};
use pfs_common::types::Pid;
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalOutputKind {
    Tail,
    Screen,
}

impl TerminalOutputKind {
    fn field_name(self) -> &'static str {
        match self {
            Self::Tail => "tail",
            Self::Screen => "screen",
        }
    }
}

pub(super) struct TerminalOutput {
    kind: TerminalOutputKind,
    value: Value,
}

impl TerminalOutput {
    pub(super) fn attach_to(self, mut response: Value) -> Value {
        response
            .as_object_mut()
            .expect("terminal response must be a JSON object")
            .insert(self.kind.field_name().to_string(), self.value);
        response
    }
}

fn output_kind(args: &Value) -> anyhow::Result<TerminalOutputKind> {
    match args.get("output") {
        None | Some(Value::Null) => Ok(TerminalOutputKind::Screen),
        Some(Value::String(value)) if value == "tail" => Ok(TerminalOutputKind::Tail),
        Some(Value::String(value)) if value == "screen" => Ok(TerminalOutputKind::Screen),
        Some(Value::String(value)) => bail!("unsupported terminal output mode: {value}"),
        Some(_) => Err(anyhow!("output must be a string")),
    }
}

pub(super) fn validate_output_args(args: &Value) -> anyhow::Result<()> {
    if output_kind(args)? == TerminalOutputKind::Screen {
        for name in ["bytes", "since_offset"] {
            if args.get(name).is_some_and(|value| !value.is_null()) {
                bail!("{name} requires output=tail; terminal output defaults to screen");
            }
        }
    }
    Ok(())
}

pub(super) async fn read_output(
    runtime: &PfsToolRuntime,
    pid: Pid,
    path: &Path,
    args: &Value,
) -> anyhow::Result<TerminalOutput> {
    validate_output_args(args)?;
    let kind = output_kind(args)?;
    let value = match kind {
        TerminalOutputKind::Tail => {
            let (bytes, lines, since_offset) = tail_args(&runtime.config, args);
            tail_file(&runtime.config, path, bytes, lines, since_offset).await?
        }
        TerminalOutputKind::Screen => screen_value(runtime, pid, path, lines_arg(args)).await?,
    };
    Ok(TerminalOutput { kind, value })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn output_defaults_to_screen_and_accepts_explicit_tail() {
        assert_eq!(output_kind(&json!({})).unwrap(), TerminalOutputKind::Screen);
        assert_eq!(
            output_kind(&json!({"output": null})).unwrap(),
            TerminalOutputKind::Screen
        );
        assert_eq!(
            output_kind(&json!({"output": "tail"})).unwrap(),
            TerminalOutputKind::Tail
        );
        assert_eq!(
            output_kind(&json!({"output": "screen"})).unwrap(),
            TerminalOutputKind::Screen
        );
    }

    #[test]
    fn output_rejects_unknown_or_non_string_values() {
        assert!(output_kind(&json!({"output": "plain"})).is_err());
        assert!(output_kind(&json!({"output": true})).is_err());
    }

    #[test]
    fn screen_output_rejects_tail_only_arguments() {
        assert!(validate_output_args(&json!({"since_offset": 1})).is_err());
        assert!(validate_output_args(&json!({"bytes": 100})).is_err());
        assert!(validate_output_args(&json!({"output": "screen", "since_offset": 1})).is_err());
        assert!(validate_output_args(&json!({"output": "screen", "bytes": 100})).is_err());
        assert!(validate_output_args(&json!({"output": "screen", "lines": 2})).is_ok());
        assert!(validate_output_args(&json!({"lines": 2})).is_ok());
        assert!(
            validate_output_args(&json!({"output": "tail", "bytes": 100, "since_offset": 0}))
                .is_ok()
        );
    }
}
