use super::*;
pub(super) fn page_start(
    doc: &Document,
    operation: &Operation,
    cursor: Option<&str>,
) -> Result<(String, usize), BrowserError> {
    let mut op = serde_json::to_value(operation).unwrap();
    op["cursor"] = Value::Null;
    let signature =
        hash(&serde_json::to_vec(&json!([doc.raw.document_id, doc.revision, op])).unwrap());
    let Some(cursor) = cursor else {
        return Ok((signature, 0));
    };
    let Some((key, offset)) = cursor.split_once(':') else {
        return Err(invalid("Invalid observation cursor"));
    };
    if key != signature {
        return Err(BrowserError::new(
            "stale_cursor",
            "Page content, document or query changed; repeat the observation without cursor",
        ));
    }
    Ok((
        signature,
        offset
            .parse()
            .map_err(|_| invalid("Invalid observation offset"))?,
    ))
}
pub(super) fn page_items(
    items: Vec<Value>,
    start: usize,
    limit: usize,
    budget: usize,
) -> Result<(Vec<Value>, usize, usize), BrowserError> {
    let total = items.len();
    if start > total {
        return Err(invalid("Observation offset exceeds result length"));
    }
    let mut out = vec![];
    let mut used = 0;
    for item in items.into_iter().skip(start).take(limit) {
        let size = serde_json::to_string(&item).unwrap().chars().count();
        if used + size > budget {
            if out.is_empty() {
                return Err(BrowserError::new(
                    "result_too_large",
                    "One item exceeds maxChars; increase the budget or query/read a smaller region",
                ));
            }
            break;
        }
        used += size;
        out.push(item);
    }
    let end = start + out.len();
    Ok((out, end, total))
}
pub(super) fn finish(
    mut result: Value,
    key: &str,
    value: Value,
    signature: &str,
    end: usize,
    total: usize,
) -> Value {
    result[key] = value;
    result["total"] = json!(total);
    result["truncated"] = json!(end < total);
    result["nextCursor"] = if end < total {
        json!(format!("{signature}:{end}"))
    } else {
        Value::Null
    };
    result
}
