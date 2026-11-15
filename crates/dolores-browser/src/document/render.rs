use super::*;
pub(super) fn block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "section"
            | "article"
            | "main"
            | "nav"
            | "li"
            | "ul"
            | "ol"
            | "tr"
            | "table"
            | "blockquote"
            | "pre"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "br"
    )
}
impl Document {
    pub(super) fn text(&self, i: usize, max: usize) -> String {
        let mut out = String::new();
        self.write(i, &mut out, max, false, false);
        out
    }
    pub(super) fn write(
        &self,
        root: usize,
        out: &mut String,
        max: usize,
        markdown: bool,
        article: bool,
    ) {
        enum Event<'a> {
            Enter(usize),
            Text(&'a str),
            Exit(usize),
        }
        let mut pending = vec![Event::Enter(root)];
        while let Some(event) = pending.pop() {
            if out.len() >= max {
                break;
            }
            let i = match event {
                Event::Text(text) => {
                    let mut end = text.len().min(max.saturating_sub(out.len()));
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    out.push_str(&text[..end]);
                    continue;
                }
                Event::Enter(i) | Event::Exit(i) => i,
            };
            let n = &self.raw.nodes[i];
            if !n.visible
                || article
                    && (matches!(n.tag.as_str(), "nav" | "aside" | "footer")
                        || matches!(
                            role(n).as_str(),
                            "navigation" | "complementary" | "contentinfo"
                        ))
            {
                continue;
            }
            let block = block(&n.tag);
            if matches!(event, Event::Exit(_)) {
                if markdown {
                    if n.tag == "a" {
                        if let Some(url) = n.attributes.get("href") {
                            out.push_str("](");
                            out.push_str(&url.replace(')', "%29"));
                            out.push(')');
                        }
                    }
                    if matches!(n.tag.as_str(), "td" | "th") {
                        out.push_str(" | ");
                    }
                    if n.tag == "pre" {
                        out.push_str("\n```\n");
                    }
                }
                if !markdown && matches!(n.tag.as_str(), "td" | "th") {
                    out.push('\t');
                }
                if block && !out.ends_with('\n') {
                    out.push('\n');
                }
                continue;
            }
            if block && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if markdown {
                if let Some(level) = n
                    .tag
                    .strip_prefix('h')
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|n| (1..=6).contains(n))
                {
                    out.push_str(&"#".repeat(level));
                    out.push(' ');
                }
                if n.tag == "li" {
                    out.push_str("- ");
                }
                if n.tag == "blockquote" {
                    out.push_str("> ");
                }
                if n.tag == "pre" {
                    out.push_str("```\n");
                }
                if n.tag == "a" && n.attributes.contains_key("href") {
                    out.push('[');
                }
            }
            pending.push(Event::Exit(i));
            if n.parts.is_empty() {
                pending.push(Event::Text(&n.text));
            }
            for part in n.parts.iter().rev() {
                match part {
                    RawPart::Text(s) => pending.push(Event::Text(s)),
                    RawPart::Child(id) => {
                        if let Some(i) = self.index.get(id) {
                            pending.push(Event::Enter(*i));
                        }
                    }
                }
            }
        }
    }
    pub(super) fn label(&self, i: usize) -> String {
        let n = &self.raw.nodes[i];
        let explicit = !n.label.trim().is_empty()
            || ["aria-label", "alt", "title", "placeholder"]
                .iter()
                .any(|a| n.attributes.get(*a).is_some_and(|s| !s.trim().is_empty()));
        if explicit {
            return clip(&name(n), 500);
        }
        if role(n) == "generic" {
            return clip(&name(n), 500);
        }
        if matches!(
            role(n).as_str(),
            "main"
                | "region"
                | "navigation"
                | "complementary"
                | "form"
                | "table"
                | "list"
                | "article"
        ) {
            return String::new();
        }
        clip(&normalize(&self.text(i, 4096)), 500)
    }
}
