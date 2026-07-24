use std::path::PathBuf;

use thiserror::Error;

const BEGIN_PATCH: &str = "*** Begin Patch";
const END_PATCH: &str = "*** End Patch";
const ADD_FILE: &str = "*** Add File: ";
const DELETE_FILE: &str = "*** Delete File: ";
const UPDATE_FILE: &str = "*** Update File: ";
const MOVE_TO: &str = "*** Move to: ";
const END_OF_FILE: &str = "*** End of File";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Hunk {
    Add {
        path: PathBuf,
        content: String,
    },
    Delete {
        path: PathBuf,
    },
    Update {
        path: PathBuf,
        move_to: Option<PathBuf>,
        chunks: Vec<UpdateChunk>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UpdateChunk {
    pub(super) context: Option<String>,
    pub(super) old_lines: Vec<String>,
    pub(super) new_lines: Vec<String>,
    pub(super) end_of_file: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid patch at line {line}: {message}")]
pub(super) struct ParseError {
    line: usize,
    message: String,
}

impl ParseError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self {
            line,
            message: message.into(),
        }
    }
}

pub(super) fn parse_patch(input: &str) -> Result<Vec<Hunk>, ParseError> {
    let normalized = input.trim();
    let lines = normalized
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect::<Vec<_>>();
    if lines.first().map(|line| line.trim()) != Some(BEGIN_PATCH) {
        return Err(ParseError::new(1, format!("expected {BEGIN_PATCH:?}")));
    }
    if lines.last().map(|line| line.trim()) != Some(END_PATCH) {
        return Err(ParseError::new(
            lines.len().max(1),
            format!("expected {END_PATCH:?}"),
        ));
    }

    let mut hunks = Vec::new();
    let mut index = 1;
    let end = lines.len() - 1;
    while index < end {
        let marker = lines[index].trim();
        if let Some(path) = marker.strip_prefix(ADD_FILE) {
            let path = parse_path(path, index + 1)?;
            index += 1;
            let mut content = String::new();
            let start_line = index + 1;
            while index < end && !is_hunk_header(lines[index]) {
                let Some(line) = lines[index].strip_prefix('+') else {
                    return Err(ParseError::new(
                        index + 1,
                        "added file lines must start with '+'",
                    ));
                };
                content.push_str(line);
                content.push('\n');
                index += 1;
            }
            if content.is_empty() {
                return Err(ParseError::new(
                    start_line,
                    "added file must contain at least one '+' line",
                ));
            }
            hunks.push(Hunk::Add { path, content });
            continue;
        }
        if let Some(path) = marker.strip_prefix(DELETE_FILE) {
            hunks.push(Hunk::Delete {
                path: parse_path(path, index + 1)?,
            });
            index += 1;
            continue;
        }
        if let Some(path) = marker.strip_prefix(UPDATE_FILE) {
            let path = parse_path(path, index + 1)?;
            index += 1;
            let (move_to, chunks, next_index) = parse_update(&lines, index, end)?;
            hunks.push(Hunk::Update {
                path,
                move_to,
                chunks,
            });
            index = next_index;
            continue;
        }
        return Err(ParseError::new(
            index + 1,
            format!("unrecognized hunk header {marker:?}"),
        ));
    }

    if hunks.is_empty() {
        return Err(ParseError::new(1, "patch contains no file hunks"));
    }
    Ok(hunks)
}

fn parse_update(
    lines: &[&str],
    mut index: usize,
    end: usize,
) -> Result<(Option<PathBuf>, Vec<UpdateChunk>, usize), ParseError> {
    let mut move_to = None;
    let mut chunks = Vec::new();
    let mut current: Option<UpdateChunk> = None;

    let mut reached_end_of_file = false;
    while index < end && !is_hunk_header(lines[index]) {
        let raw = lines[index];
        if reached_end_of_file {
            return Err(ParseError::new(
                index + 1,
                "end-of-file marker must be the final line of an update hunk",
            ));
        }
        if let Some(line) = raw.strip_prefix(' ') {
            let chunk = current.get_or_insert_with(empty_chunk);
            chunk.old_lines.push(line.to_string());
            chunk.new_lines.push(line.to_string());
            index += 1;
            continue;
        }
        if let Some(line) = raw.strip_prefix('-') {
            current
                .get_or_insert_with(empty_chunk)
                .old_lines
                .push(line.to_string());
            index += 1;
            continue;
        }
        if let Some(line) = raw.strip_prefix('+') {
            current
                .get_or_insert_with(empty_chunk)
                .new_lines
                .push(line.to_string());
            index += 1;
            continue;
        }
        if let Some(path) = raw.strip_prefix(MOVE_TO) {
            if move_to.is_some() || current.is_some() || !chunks.is_empty() {
                return Err(ParseError::new(
                    index + 1,
                    "move destination must appear once before update chunks",
                ));
            }
            move_to = Some(parse_path(path, index + 1)?);
            index += 1;
            continue;
        }
        if raw == "@@" || raw.starts_with("@@ ") {
            finish_chunk(&mut current, &mut chunks, index + 1)?;
            current = Some(UpdateChunk {
                context: raw
                    .strip_prefix("@@ ")
                    .map(str::to_string)
                    .filter(|value| !value.is_empty()),
                old_lines: Vec::new(),
                new_lines: Vec::new(),
                end_of_file: false,
            });
            index += 1;
            continue;
        }
        if raw == END_OF_FILE {
            let Some(chunk) = current.as_mut() else {
                return Err(ParseError::new(
                    index + 1,
                    "end-of-file marker requires an update chunk",
                ));
            };
            chunk.end_of_file = true;
            reached_end_of_file = true;
            index += 1;
            continue;
        }
        return Err(ParseError::new(
            index + 1,
            "update lines must start with ' ', '+', or '-'",
        ));
    }
    finish_chunk(&mut current, &mut chunks, index + 1)?;
    if chunks.is_empty() {
        return Err(ParseError::new(
            index + 1,
            "update hunk contains no changes",
        ));
    }
    Ok((move_to, chunks, index))
}

fn empty_chunk() -> UpdateChunk {
    UpdateChunk {
        context: None,
        old_lines: Vec::new(),
        new_lines: Vec::new(),
        end_of_file: false,
    }
}

fn finish_chunk(
    current: &mut Option<UpdateChunk>,
    chunks: &mut Vec<UpdateChunk>,
    line: usize,
) -> Result<(), ParseError> {
    let Some(chunk) = current.take() else {
        return Ok(());
    };
    if chunk.old_lines.is_empty() && chunk.new_lines.is_empty() {
        return Err(ParseError::new(line, "update chunk contains no lines"));
    }
    chunks.push(chunk);
    Ok(())
}

fn parse_path(value: &str, line: usize) -> Result<PathBuf, ParseError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(ParseError::new(line, "file path must not be empty"));
    }
    Ok(PathBuf::from(value))
}

fn is_hunk_header(line: &str) -> bool {
    line.starts_with(ADD_FILE) || line.starts_with(DELETE_FILE) || line.starts_with(UPDATE_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_hunk_types() {
        let hunks = parse_patch(
            "*** Begin Patch\n\
             *** Add File: added.txt\n\
             +hello\n\
             *** Update File: old.txt\n\
             *** Move to: moved.txt\n\
             @@ marker\n\
             -before\n\
             +after\n\
             *** Delete File: deleted.txt\n\
             *** End Patch",
        )
        .unwrap();

        assert_eq!(hunks.len(), 3);
        assert!(
            matches!(&hunks[0], Hunk::Add { path, content } if path == &PathBuf::from("added.txt") && content == "hello\n")
        );
        assert!(
            matches!(&hunks[1], Hunk::Update { path, move_to: Some(move_to), chunks } if path == &PathBuf::from("old.txt") && move_to == &PathBuf::from("moved.txt") && chunks.len() == 1)
        );
        assert!(
            matches!(&hunks[2], Hunk::Delete { path } if path == &PathBuf::from("deleted.txt"))
        );
    }

    #[test]
    fn rejects_invalid_update_lines() {
        let error =
            parse_patch("*** Begin Patch\n*** Update File: file.txt\n@@\ninvalid\n*** End Patch")
                .unwrap_err();
        assert!(error.to_string().contains("must start with"));
    }

    #[test]
    fn control_markers_are_allowed_as_context_content() {
        let hunks = parse_patch(concat!(
            "*** Begin Patch\n",
            "*** Update File: file.txt\n",
            "@@\n",
            " @@ literal source line\n",
            " *** Update File: literal source line\n",
            "-old\n",
            "+new\n",
            "*** End Patch",
        ))
        .unwrap();

        let Hunk::Update { chunks, .. } = &hunks[0] else {
            panic!("expected update hunk");
        };
        assert_eq!(chunks[0].old_lines[0], "@@ literal source line");
        assert_eq!(
            chunks[0].old_lines[1],
            "*** Update File: literal source line"
        );
    }
}
