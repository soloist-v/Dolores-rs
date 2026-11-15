use super::*;

pub(super) fn project(
    doc: &Document,
    refs: &mut RefRegistry,
    baselines: &mut BTreeMap<String, SnapshotBaseline>,
    operation: Operation,
) -> Result<Value, BrowserError> {
    let Operation::Snapshot {
        interactive,
        max_nodes,
        max_depth,
        max_chars,
        scope: _,
        format,
        cursor,
        compact,
        since,
    } = &operation
    else {
        unreachable!()
    };
    let mut meta = doc.meta(refs);
    meta["unit"] = json!("nodes");

    let (signature, start) = page_start(&doc, &operation, cursor.as_deref())?;
    let mut depths = vec![0usize; doc.raw.nodes.len()];
    let mut collapsed = vec![false; doc.raw.nodes.len()];
    let mut covered = vec![false; doc.raw.nodes.len()];
    let mut items = vec![];
    for (i, n) in doc.raw.nodes.iter().enumerate() {
        let parent = doc.parent(i).filter(|p| *p < i);
        let depth = parent.map_or(0, |p| depths[p]);
        depths[i] = depth;
        let parent_collapsed = parent.is_some_and(|p| collapsed[p]);
        let parent_covered = parent.is_some_and(|p| covered[p]);
        let r = role(n);
        collapsed[i] = parent_collapsed || (is_table(&r) || r == "list");
        covered[i] = parent_covered
            || matches!(
                r.as_str(),
                "heading" | "link" | "button" | "paragraph" | "code"
            );
        if !n.visible
            || *interactive && !is_interactive(n, &r)
            || *compact && !interactive && parent_collapsed
        {
            continue;
        }
        if r == "generic" && (n.text.trim().is_empty() || parent_covered) {
            continue;
        }
        if depth > *max_depth {
            continue;
        }
        let mut node = doc.node(i, refs);
        node["depth"] = json!(depth);
        depths[i] = depth + 1;
        node["position"] = json!(items.len());
        items.push(node);
    }
    let (items, end, total) = page_items(items, start, *max_nodes, *max_chars)?;
    let mut options = serde_json::to_value(&operation).unwrap();
    options["since"] = Value::Null;
    options["cursor"] = Value::Null;
    let key = hash(&serde_json::to_vec(&json!([doc.raw.document_id, options])).unwrap());
    let complete = start == 0 && end == total && !doc.raw.truncated;
    meta["mode"] = json!("full");
    if let Some(since) = since {
        meta["deltaUnavailable"] = json!("baseline_missing");
        if !complete {
            meta["deltaUnavailable"] = json!("partial_observation");
        } else if let Some(previous) = baselines.get(&key).filter(|p| p.revision == *since) {
            let old: BTreeMap<_, _> = previous
                .nodes
                .iter()
                .map(|n| (n["reference"].as_str().unwrap(), n))
                .collect();
            let current: BTreeMap<_, _> = items
                .iter()
                .map(|n| (n["reference"].as_str().unwrap(), n))
                .collect();
            let added: Vec<_> = items
                .iter()
                .filter(|n| !old.contains_key(n["reference"].as_str().unwrap()))
                .cloned()
                .collect();
            let changed: Vec<_> = items
                .iter()
                .filter(|n| {
                    old.get(n["reference"].as_str().unwrap())
                        .is_some_and(|p| *p != *n)
                })
                .cloned()
                .collect();
            let removed: Vec<_> = previous
                .nodes
                .iter()
                .filter(|n| !current.contains_key(n["reference"].as_str().unwrap()))
                .map(|n| n["reference"].clone())
                .collect();
            let changes = json!({"added":added,"changed":changed,"removed":removed});
            let full_size = if *format == SnapshotFormat::Json {
                serde_json::to_string(&items).unwrap().chars().count()
            } else {
                items
                    .iter()
                    .map(|n| {
                        line(n, n["depth"].as_u64().unwrap() as usize)
                            .chars()
                            .count()
                            + 1
                    })
                    .sum()
            };
            let delta_size = serde_json::to_string(&changes).unwrap().chars().count();
            if delta_size <= *max_chars && delta_size < full_size {
                meta.as_object_mut().unwrap().remove("deltaUnavailable");
                meta["mode"] = json!("delta");
                meta["baseRevision"] = json!(since);
                meta["changes"] = changes;
                meta["total"] = json!(total);
                meta["nextCursor"] = Value::Null;
                meta["truncated"] = json!(false);
                baselines.insert(
                    key,
                    SnapshotBaseline {
                        revision: doc.revision.clone(),
                        nodes: items,
                    },
                );
                return Ok(meta);
            }
            meta["deltaUnavailable"] = json!("delta_not_smaller");
        }
    }
    if complete {
        if baselines.len() >= 8 && !baselines.contains_key(&key) {
            if let Some(old) = baselines.keys().next().cloned() {
                baselines.remove(&old);
            }
        }
        baselines.insert(
            key,
            SnapshotBaseline {
                revision: doc.revision.clone(),
                nodes: items.clone(),
            },
        );
    }
    meta["interactive"] = json!(interactive);
    meta["compact"] = json!(compact);
    Ok(if *format == SnapshotFormat::Json {
        finish(meta, "nodes", json!(items), &signature, end, total)
    } else {
        finish(
            meta,
            "content",
            json!(
                items
                    .iter()
                    .map(|v| line(v, v["depth"].as_u64().unwrap() as usize))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            &signature,
            end,
            total,
        )
    })
}
fn line(n: &Value, depth: usize) -> String {
    let mut s = format!(
        "{}{} {} {}",
        "  ".repeat(depth.min(20)),
        n["role"].as_str().unwrap_or("generic"),
        n["reference"].as_str().unwrap(),
        serde_json::to_string(&n["name"]).unwrap()
    );
    for key in [
        "level", "href", "value", "checked", "disabled", "expanded", "selected", "required",
        "rows", "items",
    ] {
        if let Some(v) = n.get(key) {
            s.push_str(&format!(" {key}={v}"));
        }
    }
    s
}
