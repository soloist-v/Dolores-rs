use anyhow::{Result, bail};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PortablePaths {
    pub exe_dir: PathBuf,
}

impl PortablePaths {
    pub fn resolve(&self, value: &str) -> Result<PathBuf> {
        if value.trim().is_empty() || value.contains('\0') {
            bail!("A nonempty host path is required")
        }
        let value = value.replace('\\', "/");
        let path = if value == "${exe_dir}" {
            self.exe_dir.clone()
        } else if let Some(rest) = value.strip_prefix("${exe_dir}/") {
            self.exe_dir.join(rest)
        } else if Path::new(&value).is_absolute() {
            PathBuf::from(value)
        } else {
            self.exe_dir.join(value)
        };
        let mut normalized = PathBuf::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !normalized.pop() {
                        bail!("Invalid path")
                    }
                }
                other => normalized.push(other.as_os_str()),
            }
        }
        // Resolve existing ancestors, including symlinks, before reserving an identity.
        let mut ancestor = normalized.as_path();
        let mut tail = Vec::new();
        while !ancestor.exists() {
            tail.push(
                ancestor
                    .file_name()
                    .ok_or_else(|| anyhow::anyhow!("Invalid path"))?
                    .to_os_string(),
            );
            ancestor = ancestor
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Invalid path"))?;
        }
        let mut result = ancestor.canonicalize()?;
        for part in tail.into_iter().rev() {
            result.push(part);
        }
        Ok(result)
    }

    pub fn store(&self, path: &Path) -> String {
        let base = self
            .exe_dir
            .canonicalize()
            .unwrap_or_else(|_| self.exe_dir.clone());
        if let Some(relative) = relative_to(path, &base, cfg!(windows)) {
            if relative.as_os_str().is_empty() {
                "${exe_dir}".into()
            } else {
                format!(
                    "${{exe_dir}}/{}",
                    relative.to_string_lossy().replace('\\', "/")
                )
            }
        } else {
            path.to_string_lossy().replace('\\', "/")
        }
    }

    pub fn identity(&self, value: &str) -> Result<String> {
        let path = self.resolve(value)?.to_string_lossy().replace('\\', "/");
        Ok(if cfg!(windows) {
            path.to_lowercase()
        } else {
            path
        })
    }
}

fn relative_to(path: &Path, base: &Path, ignore_case: bool) -> Option<PathBuf> {
    let mut rest = path.components();
    for expected in base.components() {
        let actual = rest.next()?;
        let equal = if ignore_case {
            actual.as_os_str().to_string_lossy().to_lowercase()
                == expected.as_os_str().to_string_lossy().to_lowercase()
        } else {
            actual == expected
        };
        if !equal {
            return None;
        }
    }
    Some(rest.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_paths_follow_host_case_rules_and_component_boundaries() {
        let base = Path::new("/portable/Dolores");
        let resource = Path::new("/PORTABLE/dolores/bin/node");
        assert_eq!(
            relative_to(resource, base, true),
            Some(PathBuf::from("bin/node"))
        );
        assert_eq!(relative_to(resource, base, false), None);
        assert_eq!(
            relative_to(Path::new("/portable/Dolores-copy/bin"), base, true),
            None
        );
    }
}

pub(super) fn relative_path(value: &str) -> Result<PathBuf> {
    let value = value.replace('\\', "/");
    if value.is_empty()
        || value.starts_with('/')
        || value.contains(':')
        || value.contains('\0')
        || value.split('/').any(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            matches!(part, ".." | ".")
                || part.ends_with(['.', ' '])
                || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.len() == 4
                    && matches!(stem.as_bytes()[3], b'1'..=b'9')
        })
    {
        bail!("Package paths must be relative and cannot contain traversal: {value:?}")
    }
    Ok(PathBuf::from(value))
}
