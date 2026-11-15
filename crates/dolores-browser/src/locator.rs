use crate::BrowserError;

pub(crate) enum Locator<'a> {
    Reference(&'a str),
    Css(&'a str),
    Text { text: String, exact: bool },
}
pub const LOCATOR_DESCRIPTION: &str = "An element reference from snapshot/query, a CSS selector (optional css= prefix), or text=Loading... for a whitespace-normalized, case-insensitive substring. text=\"Loading...\" matches the complete normalized text with case sensitivity. Text actions require one matching visible element; use query and a reference to disambiguate. Wait checks all matching elements.";

pub(crate) fn parse(value: &str) -> Result<Locator<'_>, BrowserError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(BrowserError::invalid("An element locator cannot be empty"));
    }
    if let Some(text) = value.strip_prefix("text=") {
        let text = text.trim();
        let exact = text.starts_with(['\'', '"']);
        let text = if text.starts_with('"') {
            serde_json::from_str::<String>(text).map_err(|_| {
                BrowserError::invalid(
                    "Quoted text locators require a complete JSON string: text=\"Loading...\"",
                )
            })?
        } else if text.starts_with('\'') {
            if text.len() < 2 || !text.ends_with('\'') {
                return Err(BrowserError::invalid("Unclosed quoted text locator"));
            }
            let mut chars = text[1..text.len() - 1].chars();
            let mut decoded = String::new();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    let next = chars
                        .next()
                        .ok_or_else(|| BrowserError::invalid("Invalid escape in text locator"))?;
                    if !matches!(next, '\\' | '\'') {
                        decoded.push('\\');
                    }
                    decoded.push(next);
                } else {
                    decoded.push(ch);
                }
            }
            decoded
        } else {
            text.to_owned()
        };
        if text.trim().is_empty() || text.chars().count() > 2000 {
            return Err(BrowserError::invalid(
                "Text locators require 1..2000 characters",
            ));
        }
        return Ok(Locator::Text { text, exact });
    }
    if value.starts_with('@') {
        return Ok(Locator::Reference(value));
    }
    let css = value.strip_prefix("css=").unwrap_or(value).trim();
    if css.is_empty() || css.starts_with("node:") {
        return Err(BrowserError::invalid(
            "Use CSS, text=... or a snapshot/query reference",
        ));
    }
    Ok(Locator::Css(css))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_and_css_have_explicit_unambiguous_parsing() {
        assert!(
            matches!(parse("text=Loading...").unwrap(), Locator::Text {text,exact:false} if text=="Loading...")
        );
        assert!(
            matches!(parse("text=\"中文 \\\"value\\\"\"").unwrap(), Locator::Text {text,exact:true} if text=="中文 \"value\"")
        );
        assert!(
            matches!(parse("text='It\\'s ready'").unwrap(), Locator::Text {text,exact:true} if text=="It's ready")
        );
        assert!(matches!(
            parse("css=[data-note='text=Loading...']").unwrap(),
            Locator::Css(_)
        ));
        for value in [
            "",
            "text=",
            "text='unfinished",
            "text=\"unfinished",
            "node:1",
            "css=node:1",
            "css=",
        ] {
            assert!(parse(value).is_err(), "{value}");
        }
    }
}
