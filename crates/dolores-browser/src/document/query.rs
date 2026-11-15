use super::text::TextIndex;
use super::*;

pub(super) fn project(
    doc: &Document,
    refs: &mut RefRegistry,
    operation: Operation,
) -> Result<Value, BrowserError> {
    let Operation::Query {
        query,
        limit,
        max_chars,
        cursor,
        ..
    } = &operation
    else {
        unreachable!()
    };
    let mut meta = doc.meta(refs);
    meta["unit"] = json!("matches");
    let (signature, start) = page_start(doc, &operation, cursor.as_deref())?;
    let selected: BTreeSet<&str> = doc
        .raw
        .selection
        .as_ref()
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let mut text_matches = BTreeMap::new();
    let mut text_index = None;
    let matches: Vec<usize> = if let PageQuery::Text {
        text,
        mode,
        case_sensitive,
    } = query
    {
        let pattern = match mode {
            TextMatch::Regex => text.clone(),
            TextMatch::Exact => format!("\\A{}\\z", regex::escape(text)),
            TextMatch::Contains => regex::escape(text),
        };
        let regex = regex::RegexBuilder::new(&pattern)
            .case_insensitive(!case_sensitive)
            .size_limit(1_000_000)
            .build()
            .map_err(|e| invalid(&e.to_string()))?;
        let index = TextIndex::new(doc)?;
        text_matches = index.find(&regex, *mode == TextMatch::Exact);
        let ids = text_matches.keys().copied().collect();
        text_index = Some(index);
        ids
    } else {
        doc.raw
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| {
                n.visible
                    && match query {
                        PageQuery::Role {
                            role: r,
                            name,
                            exact,
                        } => {
                            role(n) == *r
                                && name.as_ref().is_none_or(|name| {
                                    if *exact {
                                        doc.label(*i) == *name
                                    } else {
                                        doc.label(*i).to_lowercase().contains(&name.to_lowercase())
                                    }
                                })
                        }
                        PageQuery::Css { .. } => selected.contains(n.id.as_str()),
                        _ => unreachable!(),
                    }
            })
            .map(|(i, _)| i)
            .collect()
    };
    let total = matches.len();
    if start > total {
        return Err(invalid("Query cursor exceeds result length"));
    }
    // Render only this page. A wildcard must not construct excerpts for every
    // DOM element just to discard almost all of them at the output boundary.
    let items = matches
        .into_iter()
        .skip(start)
        .take(*limit)
        .map(|i| {
            let mut n = doc.node(i, refs);
            let excerpt = if let Some(index) = &text_index {
                index.excerpt(&text_matches[&i])
            } else {
                clip(&normalize(&doc.text(i, 4096)), 300)
            };
            n["excerpt"] = json!(excerpt);
            let regions: Vec<_> = doc
                .ancestors(i)
                .into_iter()
                .filter(|i| {
                    matches!(
                        role(&doc.raw.nodes[*i]).as_str(),
                        "main" | "region" | "article" | "form" | "navigation"
                    )
                })
                .collect();
            n["contextTruncated"] = json!(regions.len() > 8);
            n["context"] = json!(
                regions
                    .into_iter()
                    .take(8)
                    .rev()
                    .map(|i| {
                        let label = doc.label(i);
                        if label.is_empty() {
                            role(&doc.raw.nodes[i])
                        } else {
                            clip(&label, 80)
                        }
                    })
                    .collect::<Vec<_>>()
            );
            n
        })
        .collect();
    let (items, end, _) = page_items(items, 0, *limit, *max_chars)?;
    Ok(finish(
        meta,
        "matches",
        json!(items),
        &signature,
        start + end,
        total,
    ))
}
