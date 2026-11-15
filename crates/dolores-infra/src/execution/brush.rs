use anyhow::Result;
use brush_core::{builtins, extensions::DefaultShellExtensions as Extensions};
use std::{collections::HashMap, path::Path};

pub(crate) type BrushBuiltins = HashMap<String, builtins::Registration<Extensions>>;

/// Fresh shell state per script; installers may supply their protocol builtins.
pub(crate) async fn run_brush(
    source: &str,
    cwd: &Path,
    variables: impl IntoIterator<Item = (String, String)>,
    extra_builtins: BrushBuiltins,
) -> Result<u8> {
    let mut commands =
        brush_builtins::default_builtins::<Extensions>(brush_builtins::BuiltinSet::BashMode);
    commands.extend(extra_builtins);
    let mut shell = brush_core::Shell::<Extensions>::builder()
        .builtins(commands)
        .working_dir(cwd.to_owned())
        .interactive(false)
        .profile(brush_core::ProfileLoadBehavior::Skip)
        .rc(brush_core::RcLoadBehavior::Skip)
        .build()
        .await?;
    for (key, value) in variables {
        let mut variable = brush_core::ShellVariable::new(value);
        variable.export();
        shell.env_mut().set_global(key, variable)?;
    }
    let mut parameters = shell.default_exec_params();
    parameters.process_group_policy = brush_core::ProcessGroupPolicy::SameProcessGroup;
    Ok(u8::from(
        shell
            .run_string(source, &brush_core::SourceInfo::default(), &parameters)
            .await?
            .exit_code,
    ))
}
