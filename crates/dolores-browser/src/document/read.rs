use super::*;

pub(super) fn project(
    doc: &Document,
    refs: &mut RefRegistry,
    operation: Operation,
) -> Result<Value, BrowserError> {
    let Operation::Read {
        format,
        limit,
        max_chars,
        cursor,
        ..
    } = &operation
    else {
        unreachable!()
    };
    let mut meta = doc.meta(refs);
    meta["format"] = json!(format);

    let (signature, start) = page_start(&doc, &operation, cursor.as_deref())?;
    let root = doc.root()?;
    if matches!(
        format,
        ReadFormat::Table | ReadFormat::Links | ReadFormat::Form
    ) {
        let candidates = doc.descendants(root);
        let items = match format {
            ReadFormat::Table => {
                let tables: Vec<_> = if is_table(&role(&doc.raw.nodes[root])) {
                    vec![root]
                } else {
                    candidates
                        .iter()
                        .copied()
                        .filter(|i| {
                            doc.raw.nodes[*i].visible && is_table(&role(&doc.raw.nodes[*i]))
                        })
                        .collect()
                };
                if tables.len() != 1 {
                    return Err(BrowserError::new(
                        "ambiguous_table",
                        "Read exactly one table; query by role=table and use its reference",
                    ));
                }
                let table = tables[0];
                meta["table"] = doc.node(table, refs);
                table_rows(doc, refs, table)
            }
            ReadFormat::Links | ReadFormat::Form => candidates
                .into_iter()
                .filter(|i| {
                    let n = &doc.raw.nodes[*i];
                    n.visible
                        && if *format == ReadFormat::Links {
                            role(n) == "link" && n.attributes.contains_key("href")
                        } else {
                            is_interactive(n, &role(n)) && role(n) != "link"
                        }
                })
                .map(|i| doc.node(i, refs))
                .collect(),
            _ => unreachable!(),
        };
        meta["unit"] = json!(if *format == ReadFormat::Table {
            "rows"
        } else {
            "items"
        });
        let (items, end, total) = page_items(items, start, *limit, *max_chars)?;
        return Ok(finish(
            meta,
            if *format == ReadFormat::Table {
                "rows"
            } else {
                "items"
            },
            json!(items),
            &signature,
            end,
            total,
        ));
    }
    let value = if matches!(
        format,
        ReadFormat::Html | ReadFormat::Value | ReadFormat::Attributes
    ) {
        doc.raw.raw_value.clone().unwrap_or(Value::Null)
    } else {
        let root = if *format == ReadFormat::Article {
            doc.descendants(root)
                .into_iter()
                .find(|i| role(&doc.raw.nodes[*i]) == "article")
                .or_else(|| {
                    doc.descendants(root)
                        .into_iter()
                        .find(|i| role(&doc.raw.nodes[*i]) == "main")
                })
                .unwrap_or(root)
        } else {
            root
        };
        let mut text = String::new();
        doc.write(
            root,
            &mut text,
            16 * 1024 * 1024,
            matches!(format, ReadFormat::Markdown | ReadFormat::Article),
            *format == ReadFormat::Article,
        );
        json!(text.trim())
    };
    if let Some(s) = value.as_str() {
        let total = s.chars().count();
        if start > total {
            return Err(invalid("Read cursor exceeds content length"));
        }
        let text: String = s.chars().skip(start).take(*max_chars).collect();
        let end = start + text.chars().count();
        meta["unit"] = json!("characters");
        meta["offset"] = json!(start);
        meta["format"] = json!(format);
        return Ok(finish(meta, "value", json!(text), &signature, end, total));
    }
    if serde_json::to_string(&value).unwrap().chars().count() > *max_chars {
        return Err(BrowserError::new(
            "result_too_large",
            "Attributes exceed maxChars; choose a smaller element or increase the budget",
        ));
    }
    if start != 0 {
        return Err(invalid("An object read has no continuation"));
    }
    meta["unit"] = json!("objects");
    Ok(finish(meta, "value", value, &signature, 1, 1))
}

fn table_rows(doc: &Document, refs: &mut RefRegistry, table: usize) -> Vec<Value> {
    let mut rows = Vec::new();
    for row in doc.descendants(table) {
        let n = &doc.raw.nodes[row];
        if !n.visible
            || role(n) != "row"
            || doc
                .ancestors(row)
                .into_iter()
                .find(|i| is_table(&role(&doc.raw.nodes[*i])))
                != Some(table)
        {
            continue;
        }
        let mut cells = Vec::new();
        for i in doc.descendants(row) {
            let n = &doc.raw.nodes[i];
            let r = role(n);
            if !n.visible
                || !matches!(
                    r.as_str(),
                    "cell" | "gridcell" | "columnheader" | "rowheader"
                )
                || doc
                    .ancestors(i)
                    .into_iter()
                    .find(|i| role(&doc.raw.nodes[*i]) == "row")
                    != Some(row)
            {
                continue;
            }
            cells.push(json!({"reference":refs.register(&n.id),"text":normalize(&doc.text(i,16*1024*1024)),"header":n.tag=="th" || matches!(r.as_str(),"columnheader"|"rowheader"),"scope":n.attributes.get("scope"),"colSpan":n.attributes.get("colspan").or_else(||n.attributes.get("aria-colspan")).and_then(|s|s.parse::<usize>().ok()).filter(|n|*n>0).unwrap_or(1),"rowSpan":n.attributes.get("rowspan").or_else(||n.attributes.get("aria-rowspan")).and_then(|s|s.parse::<usize>().ok()).unwrap_or(1)}));
        }
        rows.push(json!({"reference":refs.register(&doc.raw.nodes[row].id),"cells":cells}));
    }
    rows
}
