use super::*;

fn raw(text: &str) -> RawDocument {
    let mut value = json!({"documentId":"doc-one","url":"https://example.test/","title":"Guide","truncated":false,"nodes":[
        {"id":"body","tag":"body","depth":0,"text":"","visible":true,"parts":[{"child":"main"}]},
        {"id":"main","tag":"main","depth":1,"parent":"body","text":"","visible":true,"attributes":{"aria-label":"Guide"},"parts":[{"child":"heading"},{"child":"text"},{"child":"button"},{"child":"link"}]},
        {"id":"heading","tag":"h2","depth":2,"parent":"main","text":"Requirements","visible":true},
        {"id":"text","tag":"p","depth":2,"parent":"main","text":text,"visible":true},
        {"id":"button","tag":"button","depth":2,"parent":"main","text":"","visible":true,"attributes":{"aria-expanded":"false"},"parts":[{"text":"Save "},{"child":"span"}]},
        {"id":"span","tag":"span","depth":3,"parent":"button","text":"changes","visible":true},
        {"id":"link","tag":"a","depth":2,"parent":"main","text":"Docs","visible":true,"attributes":{"href":"https://example.test/docs"}}
    ]});
    for node in value["nodes"].as_array_mut().unwrap() {
        node["disabled"] = json!(false);
    }
    serde_json::from_value(value).unwrap()
}
fn op(v: Value) -> Operation {
    serde_json::from_value(v).unwrap()
}
#[test]
fn compact_overview_preserves_semantics_and_query_refs_are_actionable() {
    let mut e = DomEngine::default();
    let overview = e
        .observe(raw("Read here"), op(json!({"action":"snapshot"})))
        .unwrap();
    let content = overview["content"].as_str().unwrap();
    assert!(content.contains("level=2"));
    assert!(content.contains("href=\"https://example.test/docs\""));
    assert!(content.contains("expanded=false"));
    assert_eq!(content.matches("Save changes").count(), 1);
    let query=e.observe(raw("Read here"),op(json!({"action":"query","query":{"by":"role","role":"button","name":"Save changes","exact":true}}))).unwrap();
    assert_eq!(query["total"], 1);
    let reference = query["matches"][0]["reference"].as_str().unwrap();
    assert_eq!(
        e.prepare("doc-one", op(json!({"action":"click","locator":reference})))
            .unwrap()["locator"],
        "node:button"
    );
    let mut scoped = raw("Read here");
    scoped.scope = Some("text".into());
    scoped.nodes.retain(|n| n.id == "text");
    e.observe(scoped, op(json!({"action":"snapshot","scope":"p"})))
        .unwrap();
    assert!(
        e.prepare("doc-one", op(json!({"action":"click","locator":reference})))
            .is_ok(),
        "scoped reads must not invalidate unrelated refs"
    );
}
#[test]
fn unicode_pagination_is_exact_and_stale_or_foreign_cursors_are_rejected() {
    let original = "中🙂文".repeat(1500);
    let mut e = DomEngine::default();
    let request = json!({"action":"read","locator":"p","maxChars":1024});
    let mut cursor = Value::Null;
    let mut joined = String::new();
    loop {
        let mut r = request.clone();
        r["cursor"] = cursor.clone();
        let result = e.observe(raw(&original), op(r)).unwrap();
        joined.push_str(result["value"].as_str().unwrap());
        cursor = result["nextCursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    // The synthetic fixture contains a full page; live drivers supply just the selected region.
    assert!(joined.contains(&original));
    let first = e.observe(raw(&original), op(request.clone())).unwrap();
    let mut next = request.clone();
    next["cursor"] = first["nextCursor"].clone();
    assert_eq!(
        e.observe(raw("changed"), op(next.clone()))
            .unwrap_err()
            .code,
        "stale_cursor"
    );
    next["locator"] = json!("main");
    assert_eq!(
        e.observe(raw(&original), op(next)).unwrap_err().code,
        "stale_cursor"
    );
}
#[test]
fn text_query_returns_deepest_matches_and_reports_incomplete_sources() {
    let mut e = DomEngine::default();
    let mut document = raw("Linux 6.8 安装要求");
    document.truncated = true;
    let result=e.observe(document,op(json!({"action":"query","query":{"by":"text","text":"linux\\s+6\\.8","mode":"regex"}}))).unwrap();
    assert_eq!(result["total"], 1);
    assert_eq!(result["matches"][0]["role"], "paragraph");
    assert_eq!(result["sourceTruncated"], true);
    assert!(
        op(json!({"action":"query","query":{"by":"text","text":"[","mode":"regex"}}))
            .validate()
            .is_err()
    );
}
#[test]
fn tables_keep_headers_spans_and_row_pagination() {
    let mut document: Value = serde_json::to_value(raw("none")).unwrap();
    document["scope"] = json!("table");
    document["nodes"] = json!([
        {"id":"table","tag":"table","depth":0,"visible":true,"text":"","parts":[{"child":"row1"},{"child":"row2"}]},
        {"id":"row1","parent":"table","tag":"tr","depth":1,"visible":true,"text":"","parts":[{"child":"head"}]},
        {"id":"head","parent":"row1","tag":"th","depth":2,"visible":true,"text":"Environment","attributes":{"colspan":"2","scope":"col"}},
        {"id":"row2","parent":"table","tag":"tr","depth":1,"visible":true,"text":"","parts":[{"child":"cell"}]},
        {"id":"cell","parent":"row2","tag":"td","depth":2,"visible":true,"text":"Python"}
    ]);
    for node in document["nodes"].as_array_mut().unwrap() {
        node["disabled"] = json!(false);
    }
    let mut e = DomEngine::default();
    let mut request = json!({"action":"read","format":"table","limit":1});
    let first = e
        .observe(
            serde_json::from_value(document.clone()).unwrap(),
            op(request.clone()),
        )
        .unwrap();
    assert_eq!(first["rows"][0]["cells"][0]["colSpan"], 2);
    assert_eq!(first["rows"][0]["cells"][0]["header"], true);
    assert_eq!(first["total"], 2);
    request["cursor"] = first["nextCursor"].clone();
    let second = e
        .observe(
            serde_json::from_value(document.clone()).unwrap(),
            op(request.clone()),
        )
        .unwrap();
    assert_eq!(second["rows"][0]["cells"][0]["text"], "Python");
    assert!(second["nextCursor"].is_null());
    for node in document["nodes"].as_array_mut().unwrap() {
        let role = match node["tag"].as_str().unwrap() {
            "table" => "grid",
            "tr" => "row",
            "th" => "columnheader",
            _ => "gridcell",
        };
        if !node["attributes"].is_object() {
            node["attributes"] = json!({});
        }
        node["attributes"]["role"] = json!(role);
        node["tag"] = json!("div");
        if node["attributes"]["colspan"].is_string() {
            let span = node["attributes"]
                .as_object_mut()
                .unwrap()
                .remove("colspan")
                .unwrap();
            node["attributes"]["aria-colspan"] = span;
        }
    }
    request["cursor"] = Value::Null;
    let grid = e
        .observe(serde_json::from_value(document).unwrap(), op(request))
        .unwrap();
    assert_eq!(grid["table"]["role"], "grid");
    assert_eq!(grid["rows"][0]["cells"][0]["colSpan"], 2);
}

#[test]
fn delta_snapshots_preserve_node_identity_and_fall_back_for_missing_or_partial_baselines() {
    let mut e = DomEngine::default();
    let before = e
        .observe(
            raw("before"),
            op(json!({"action":"snapshot","format":"json"})),
        )
        .unwrap();
    let after = e
        .observe(
            raw("after"),
            op(json!({"action":"snapshot","format":"json","since":before["revision"]})),
        )
        .unwrap();
    assert_eq!(after["mode"], "delta");
    assert_eq!(after["changes"]["changed"].as_array().unwrap().len(), 1);
    assert_eq!(after["changes"]["changed"][0]["name"], "after");
    let missing = e
        .observe(
            raw("after"),
            op(json!({"action":"snapshot","format":"json","since":"not-a-baseline"})),
        )
        .unwrap();
    assert_eq!(missing["mode"], "full");
    assert!(missing["nodes"].is_array());
    let partial = e
        .observe(
            raw("after"),
            op(json!({"action":"snapshot","format":"json","maxNodes":1,"since":after["revision"]})),
        )
        .unwrap();
    assert_eq!(partial["mode"], "full");
    assert_eq!(partial["deltaUnavailable"], "partial_observation");
}

#[test]
fn deep_layout_wrappers_do_not_hide_content_or_require_recursive_traversal() {
    let depth = 3000usize;
    let mut nodes = Vec::new();
    for i in 0..depth {
        nodes.push(json!({"id":i.to_string(),"parent":if i==0 {None} else {Some((i-1).to_string())},"tag":"div","depth":i,"text":"","visible":true,"disabled":false,"parts":[{"child":(i+1).to_string()}]}));
    }
    nodes.push(json!({"id":depth.to_string(),"parent":(depth-1).to_string(),"tag":"p","depth":depth,"text":"deep needle","visible":true,"disabled":false}));
    let raw = || {
        serde_json::from_value(
            json!({"documentId":"deep","url":"https://example.test","title":"deep","nodes":nodes}),
        )
        .unwrap()
    };
    let mut e = DomEngine::default();
    assert!(
        e.observe(raw(), op(json!({"action":"snapshot","maxDepth":3})))
            .unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("deep needle")
    );
    assert_eq!(
        e.observe(
            raw(),
            op(json!({"action":"query","query":{"by":"text","text":"deep needle"}}))
        )
        .unwrap()["total"],
        1
    );
    assert_eq!(
        e.observe(raw(), op(json!({"action":"read"}))).unwrap()["value"],
        "deep needle"
    );
}

#[test]
fn malformed_dom_cannot_loop_or_invalidate_a_valid_reference_registry() {
    let mut e = DomEngine::default();
    let before = e
        .observe(
            raw("valid"),
            op(json!({"action":"query","query":{"by":"role","role":"button"}})),
        )
        .unwrap();
    let reference = before["matches"][0]["reference"].as_str().unwrap();
    let mut cyclic = raw("bad");
    cyclic.document_id = "malformed".into();
    cyclic.nodes[0].parts.push(RawPart::Child("body".into()));
    assert_eq!(
        e.observe(cyclic, op(json!({"action":"read"})))
            .unwrap_err()
            .code,
        "invalid_dom"
    );
    assert!(
        e.prepare("doc-one", op(json!({"action":"click","locator":reference})))
            .is_ok()
    );
    let mut duplicate = raw("bad");
    duplicate.nodes[1].id = "body".into();
    assert_eq!(
        e.observe(duplicate, op(json!({"action":"snapshot"})))
            .unwrap_err()
            .code,
        "invalid_dom"
    );
}

#[test]
fn text_index_matches_across_inline_nodes_and_exact_queries_use_node_boundaries() {
    let mut e = DomEngine::default();
    for mode in ["contains", "exact"] {
        let found=e.observe(raw("other text"),op(json!({"action":"query","query":{"by":"text","text":"Save changes","mode":mode}}))).unwrap();
        assert_eq!(found["total"], 1);
        assert_eq!(found["matches"][0]["role"], "button");
    }
    let mut document = raw("unused");
    document.nodes[0].parts = vec![RawPart::Text("a".into()), RawPart::Child("main".into())];
    document.nodes[1].parts = vec![RawPart::Child("text".into())];
    document.nodes[3].text = "aa".into();
    let found = e
        .observe(
            document,
            op(json!({"action":"query","query":{"by":"text","text":"aa","mode":"exact"}})),
        )
        .unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(found["matches"][0]["role"], "paragraph");
}
