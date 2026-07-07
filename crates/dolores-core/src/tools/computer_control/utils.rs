pub(super) fn normalize_name(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '-' | '=' | '[' | ']' | '\\' | ';' | '\'' | '`' | ',' | '.' | '/'
                )
        })
        .collect()
}
