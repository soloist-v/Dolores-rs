use anyhow::{Result, bail};

use super::parser::UpdateChunk;

pub(super) fn apply_chunks(content: &str, path: &str, chunks: &[UpdateChunk]) -> Result<String> {
    let had_trailing_newline = content.ends_with('\n');
    let mut lines = content.split('\n').map(str::to_string).collect::<Vec<_>>();
    if had_trailing_newline {
        lines.pop();
    }

    let mut replacements = Vec::with_capacity(chunks.len());
    let mut search_from = 0;
    for chunk in chunks {
        let context_end = match &chunk.context {
            Some(context) => {
                let Some(index) =
                    find_sequence(&lines, std::slice::from_ref(context), search_from, false)
                else {
                    bail!("failed to find context {context:?} in {path}");
                };
                index + 1
            }
            None => search_from,
        };

        if chunk.old_lines.is_empty() {
            let index = lines.len();
            replacements.push((index, 0, chunk.new_lines.clone()));
            continue;
        }

        let mut old_lines = chunk.old_lines.as_slice();
        let mut new_lines = chunk.new_lines.as_slice();
        let mut found = find_sequence(&lines, old_lines, context_end, chunk.end_of_file);
        if found.is_none() && old_lines.last().is_some_and(String::is_empty) {
            old_lines = &old_lines[..old_lines.len() - 1];
            if new_lines.last().is_some_and(String::is_empty) {
                new_lines = &new_lines[..new_lines.len() - 1];
            }
            found = find_sequence(&lines, old_lines, context_end, chunk.end_of_file);
        }
        let Some(index) = found else {
            bail!(
                "failed to find expected lines in {path}:\n{}",
                chunk.old_lines.join("\n")
            );
        };
        replacements.push((index, old_lines.len(), new_lines.to_vec()));
        search_from = index + old_lines.len();
    }

    replacements.sort_by_key(|(index, _, _)| *index);
    for (index, old_len, new_lines) in replacements.into_iter().rev() {
        lines.splice(index..index + old_len, new_lines);
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

fn find_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start.min(lines.len()));
    }
    if pattern.len() > lines.len() {
        return None;
    }
    let last = lines.len() - pattern.len();
    let start = start.min(last.saturating_add(1));
    if eof && matches_at(lines, pattern, last, MatchMode::Exact) {
        return Some(last);
    }
    for mode in [
        MatchMode::Exact,
        MatchMode::TrimEnd,
        MatchMode::Trim,
        MatchMode::Normalized,
    ] {
        if eof && matches_at(lines, pattern, last, mode) {
            return Some(last);
        }
        for index in start..=last {
            if matches_at(lines, pattern, index, mode) {
                return Some(index);
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
enum MatchMode {
    Exact,
    TrimEnd,
    Trim,
    Normalized,
}

fn matches_at(lines: &[String], pattern: &[String], index: usize, mode: MatchMode) -> bool {
    lines[index..index + pattern.len()]
        .iter()
        .zip(pattern)
        .all(|(actual, expected)| match mode {
            MatchMode::Exact => actual == expected,
            MatchMode::TrimEnd => actual.trim_end() == expected.trim_end(),
            MatchMode::Trim => actual.trim() == expected.trim(),
            MatchMode::Normalized => normalize_line(actual) == normalize_line(expected),
        })
}

fn normalize_line(value: &str) -> String {
    value
        .trim()
        .chars()
        .map(|ch| match ch {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' => '\'',
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' => '"',
            '\u{00a0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200a}' | '\u{202f}' | '\u{205f}'
            | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(old: &[&str], new: &[&str]) -> UpdateChunk {
        UpdateChunk {
            context: None,
            old_lines: old.iter().map(|line| (*line).to_string()).collect(),
            new_lines: new.iter().map(|line| (*line).to_string()).collect(),
            end_of_file: false,
        }
    }

    #[test]
    fn applies_multiple_chunks_without_index_drift() {
        let updated = apply_chunks(
            "one\ntwo\nthree\nfour\n",
            "file.txt",
            &[
                chunk(&["one"], &["first", "second"]),
                chunk(&["four"], &["last"]),
            ],
        )
        .unwrap();
        assert_eq!(updated, "first\nsecond\ntwo\nthree\nlast\n");
    }

    #[test]
    fn tolerates_whitespace_and_unicode_punctuation() {
        let updated = apply_chunks(
            "  value = \u{201c}old\u{201d};  \n",
            "file.txt",
            &[chunk(&["value = \"old\";"], &["value = \"new\";"])],
        )
        .unwrap();
        assert_eq!(updated, "value = \"new\";\n");
    }

    #[test]
    fn pure_addition_does_not_hide_later_matches() {
        let updated = apply_chunks(
            "line1\nline2\nline3\n",
            "file.txt",
            &[
                chunk(&[], &["after-context", "second-line"]),
                chunk(
                    &["line1", "line2", "line3"],
                    &["line1", "line2-replacement"],
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            updated,
            "line1\nline2-replacement\nafter-context\nsecond-line\n"
        );
    }
}
