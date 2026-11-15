//! Real WebKit/WebView2 integration, isolated from the user's application data.
//! Linux: xvfb-run -a cargo run -p dolores-sidecar --example webview_browser_smoke --release
use anyhow::{Context, Result, ensure};
use base64::Engine;
use dolores_server::{BrowserHost, BrowserRequest, BrowserSession};
use dolores_sidecar_lib::webview_browser::WebviewBrowserHost;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

async fn request(
    session: &Arc<dyn BrowserSession>,
    tab: Option<&str>,
    operation: Value,
) -> Result<Value> {
    let context = format!("browser request {operation} tab {tab:?}");
    let request: BrowserRequest =
        serde_json::from_value(json!({"tabId":tab,"operation":operation,"timeoutMs":10000}))?;
    session
        .execute(request, CancellationToken::new())
        .await
        .map_err(|error| anyhow::anyhow!("{context}: {error}"))
}
async fn scenario(app: tauri::AppHandle) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let fixture = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut bytes = [0u8; 8192];
                let size = socket.read(&mut bytes).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&bytes[..size]);
                let label = if request.starts_with("GET /two ") {
                    "Second"
                } else {
                    "First"
                };
                let body = format!(
                    r#"<!doctype html><html><head><title>{label}</title></head><body>
                    <h1>{label}</h1><label>Name <input id="name"></label>
                    <button id="save" onclick="document.querySelector('#status').textContent=document.querySelector('#name').value">Save</button>
                    <div id="status">ready</div><a href="/two">Next</a></body></html>"#
                );
                let body = if request.starts_with("GET /capture ") {
                    r#"<!doctype html><html><head><title>Capture</title><style>html,body{margin:0;background:rgb(10,40,70)}#red{position:absolute;left:0;top:0;width:128px;height:128px;background:rgb(220,30,50)}canvas{position:absolute;left:160px;top:0}</style></head><body><div id="red"></div><canvas id="paint" width="80" height="80"></canvas><script>const c=document.querySelector('canvas').getContext('2d');c.fillStyle='rgb(20,200,60)';c.fillRect(0,0,80,80)</script></body></html>"#.to_owned()
                } else if request.starts_with("GET /observations ") {
                    include_str!(
                        "../../../../crates/dolores-browser/tests/fixtures/observations.html"
                    )
                    .to_owned()
                } else {
                    body
                };
                let csp = if request.starts_with("GET /strict ") {
                    "Content-Security-Policy: default-src 'self'; script-src 'none'\r\n"
                } else {
                    ""
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n{csp}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    let host = WebviewBrowserHost::new(app.clone());
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let changed = {
        let changes = changes.clone();
        Arc::new(move || {
            changes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })
    };
    let session = host
        .open(
            temp.path().join("one"),
            CancellationToken::new(),
            changed.clone(),
        )
        .await?;
    ensure!(
        session.page_count() == 0,
        "new session starts without native windows"
    );
    ensure!(
        request(&session, None, json!({"action":"snapshot"}))
            .await
            .unwrap_err()
            .to_string()
            .contains("no_active_tab")
    );
    println!("WebView smoke: opening first page");
    let opened = request(
        &session,
        None,
        json!({"action":"new_tab","url":format!("{origin}/one"),"active":false}),
    )
    .await?;
    ensure!(
        opened["url"] == format!("{origin}/one"),
        "initial URL: {opened}"
    );
    let id = opened["tabId"].as_str().context("tabId")?;
    let existing_window = app
        .get_webview(&format!("browser-page-{id}"))
        .context("page")?
        .window();
    ensure!(
        !existing_window.is_visible()? && session.is_open(),
        "agent pages must start in one hidden browser window"
    );
    println!("WebView smoke: capturing an inactive page before showing the browser");
    let capture = request(
        &session,
        None,
        json!({"action":"new_tab","url":format!("{origin}/capture"),"active":false}),
    )
    .await?;
    let capture_id = capture["tabId"].as_str().context("capture tab")?;
    println!("WebView smoke: active defaults, explicit background targets and tab management");
    let tabs = request(&session, None, json!({"action":"tabs"})).await?;
    ensure!(
        tabs["activeTabId"] == id && tabs["tabs"].as_array().unwrap().len() == 2,
        "tabs: {tabs}"
    );
    ensure!(
        tabs["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tab| tab["active"] == (tab["tabId"] == id))
    );
    ensure!(
        request(
            &session,
            None,
            json!({"action":"evaluate","expression":"document.title"})
        )
        .await?
            == "First"
    );
    ensure!(
        request(
            &session,
            Some(capture_id),
            json!({"action":"evaluate","expression":"document.title"})
        )
        .await?
            == "Capture"
    );
    ensure!(
        request(&session, None, json!({"action":"tabs"})).await?["activeTabId"] == id,
        "explicit background operations must not select the tab"
    );
    ensure!(
        request(&session, Some("missing-tab"), json!({"action":"snapshot"}))
            .await
            .unwrap_err()
            .to_string()
            .contains("tab_not_found")
    );
    request(&session, Some(capture_id), json!({"action":"activate_tab"})).await?;
    ensure!(
        request(
            &session,
            None,
            json!({"action":"evaluate","expression":"document.title"})
        )
        .await?
            == "Capture"
    );
    request(&session, Some(id), json!({"action":"activate_tab"})).await?;
    let shot = request(&session, Some(capture_id), json!({"action":"screenshot"})).await?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(shot["data"].as_str().context("PNG data")?)?;
    let image = image::load_from_memory(&bytes)?.to_rgb8();
    ensure!(
        image.width() > 240 && image.height() > 128,
        "screenshot must have a real viewport: {}x{}",
        image.width(),
        image.height()
    );
    let viewport = request(
        &session,
        Some(capture_id),
        json!({"action":"evaluate","expression":"window.innerWidth"}),
    )
    .await?;
    let width = viewport.as_f64().context("viewport width")?;
    ensure!(
        width > 0.0,
        "background page must keep its allocated viewport: {viewport}"
    );
    let scale = image.width() as f64 / width;
    ensure!(
        image
            .get_pixel((32.0 * scale) as u32, (32.0 * scale) as u32)
            .0
            == [220, 30, 50],
        "screenshot must contain rendered CSS, not a blank image"
    );
    ensure!(
        image
            .get_pixel((192.0 * scale) as u32, (32.0 * scale) as u32)
            .0
            == [20, 200, 60],
        "screenshot must include actual canvas pixels"
    );
    ensure!(
        shot["width"] == image.width()
            && shot["height"] == image.height()
            && shot["fullPage"] == false,
        "screenshot metadata must match PNG"
    );
    ensure!(
        !existing_window.is_visible()?,
        "screenshot must not reveal the browser window"
    );
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let window = existing_window.clone();
        existing_window.run_on_main_thread(move || {
            use gtk::prelude::*;
            let skip = window
                .gtk_window()
                .unwrap()
                .property::<bool>("skip-taskbar-hint");
            let _ = tx.send(skip);
        })?;
        ensure!(
            rx.await?,
            "browser utility window must stay out of the taskbar"
        );
    }
    session.show().await?;
    println!("WebView smoke: capturing an inactive tab while the browser is visible");
    let visible_shot = request(&session, Some(capture_id), json!({"action":"screenshot"})).await?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(visible_shot["data"].as_str().context("visible PNG")?)?;
    let visible_image = image::load_from_memory(&bytes)?.to_rgb8();
    ensure!(
        visible_image
            .get_pixel((32.0 * scale) as u32, (32.0 * scale) as u32)
            .0
            == [220, 30, 50],
        "visible-window background tab screenshot must retain CSS pixels"
    );
    ensure!(
        visible_image
            .get_pixel((192.0 * scale) as u32, (32.0 * scale) as u32)
            .0
            == [20, 200, 60],
        "visible-window background tab screenshot must retain canvas pixels"
    );
    #[cfg(target_os = "linux")]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.get_webview(&format!("browser-page-{capture_id}"))
            .context("capture page")?
            .with_webview(move |view| {
                use gtk::prelude::*;
                let _ = tx.send(view.inner().is_visible());
            })?;
        ensure!(
            !rx.await?,
            "capturing an inactive tab must restore its native hidden state"
        );
    }
    request(&session, Some(capture_id), json!({"action":"close_tab"})).await?;
    ensure!(request(&session, None, json!({"action":"tabs"})).await?["activeTabId"] == id);
    let disposable = request(
        &session,
        None,
        json!({"action":"new_tab","url":"about:blank","active":true}),
    )
    .await?;
    ensure!(
        request(&session, None, json!({"action":"tabs"})).await?["activeTabId"]
            == disposable["tabId"]
    );
    request(&session, None, json!({"action":"close_tab"})).await?;
    ensure!(
        request(&session, None, json!({"action":"tabs"})).await?["activeTabId"] == id,
        "closing the active tab must select a remaining tab"
    );
    ensure!(
        existing_window.is_visible()? && session.page_count() == 1,
        "show must reveal the existing window"
    );
    existing_window.close()?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while existing_window.is_visible().unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    ensure!(
        session.is_open() && session.page_count() == 1,
        "titlebar close must hide without closing tabs"
    );
    session.show().await?;
    ensure!(
        existing_window.is_visible()? && session.page_count() == 1,
        "show must restore the hidden window and preserve pages"
    );
    println!("WebView smoke: exercising shared text observations");
    let observation = request(
        &session,
        None,
        json!({"action":"new_tab","url":format!("{origin}/observations"),"active":false}),
    )
    .await?;
    let ot = observation["tabId"].as_str().context("observation tab")?;
    let overview = request(&session, Some(ot), json!({"action":"snapshot"})).await?;
    ensure!(
        overview["content"]
            .as_str()
            .is_some_and(|s| s.contains("安装指南")),
        "overview: {overview}"
    );
    let found = request(
        &session,
        Some(ot),
        json!({"action":"query","query":{"by":"text","text":"needle-after-overview"}}),
    )
    .await?;
    ensure!(found["total"] == 1, "query beyond overview: {found}");
    let buttons = request(
        &session,
        Some(ot),
        json!({"action":"query","query":{"by":"role","role":"button","name":"提交","exact":true}}),
    )
    .await?;
    let submit = buttons["matches"][0]["reference"]
        .as_str()
        .context("submit ref")?;
    request(
        &session,
        Some(ot),
        json!({"action":"snapshot","scope":"#intro"}),
    )
    .await?;
    let baseline = request(
        &session,
        Some(ot),
        json!({"action":"snapshot","scope":"form"}),
    )
    .await?;
    request(
        &session,
        Some(ot),
        json!({"action":"click","locator":submit}),
    )
    .await?;
    let delta = request(
        &session,
        Some(ot),
        json!({"action":"snapshot","scope":"form","since":baseline["revision"]}),
    )
    .await?;
    ensure!(
        delta["mode"] == "delta"
            && delta["changes"]["changed"]
                .as_array()
                .is_some_and(|nodes| nodes.iter().any(|n| n["expanded"] == true)),
        "delta: {delta}"
    );
    ensure!(
        request(
            &session,
            Some(ot),
            json!({"action":"read","locator":"#status"})
        )
        .await?["value"]
            == "已提交"
    );
    let first = request(
        &session,
        Some(ot),
        json!({"action":"read","locator":"#long","maxChars":1024}),
    )
    .await?;
    let old_cursor = first["nextCursor"].clone();
    let mut page = first;
    let mut text = String::new();
    loop {
        text.push_str(page["value"].as_str().context("text")?);
        if page["nextCursor"].is_null() {
            break;
        }
        page = request(
            &session,
            Some(ot),
            json!({"action":"read","locator":"#long","maxChars":1024,"cursor":page["nextCursor"]}),
        )
        .await?;
    }
    ensure!(
        text == "中文🙂".repeat(1500),
        "Unicode pagination must be lossless"
    );
    let table = request(
        &session,
        Some(ot),
        json!({"action":"read","locator":"#requirements","format":"table","limit":1}),
    )
    .await?;
    ensure!(
        table["total"] == 3 && table["rows"][0]["cells"][0]["header"] == true,
        "table: {table}"
    );
    let row=request(&session,Some(ot),json!({"action":"read","locator":"#requirements","format":"table","limit":1,"cursor":table["nextCursor"]})).await?;
    ensure!(row["rows"][0]["cells"][0]["text"] == "Python");
    let article = request(
        &session,
        Some(ot),
        json!({"action":"read","format":"article","maxChars":30000}),
    )
    .await?;
    ensure!(
        article["value"]
            .as_str()
            .is_some_and(|s| s.contains("系统要求") && !s.contains("无关导航"))
    );
    request(&session,Some(ot),json!({"action":"evaluate","expression":"document.querySelector('#long').textContent='changed'"})).await?;
    ensure!(
        request(
            &session,
            Some(ot),
            json!({"action":"read","locator":"#long","maxChars":1024,"cursor":old_cursor})
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("stale_cursor")
    );
    request(&session, Some(ot), json!({"action":"close_tab"})).await?;
    println!("WebView smoke: page loaded, exercising DOM and Promise evaluation");
    let snapshot = request(
        &session,
        Some(id),
        json!({"action":"snapshot","format":"json"}),
    )
    .await?;
    let button = snapshot["nodes"]
        .as_array()
        .context("nodes")?
        .iter()
        .find(|node| node["role"] == "button")
        .context("button")?["reference"]
        .as_str()
        .context("reference")?
        .to_owned();
    request(
        &session,
        Some(id),
        json!({"action":"fill","locator":"#name","text":"你好 WebView"}),
    )
    .await?;
    request(
        &session,
        Some(id),
        json!({"action":"click","locator":button}),
    )
    .await?;
    let result = request(
        &session,
        Some(id),
        json!({"action":"read","locator":"#status"}),
    )
    .await?;
    ensure!(result["value"] == "你好 WebView", "DOM result: {result}");
    let evaluated=request(&session,Some(id),json!({"action":"evaluate","expression":"Promise.resolve(document.querySelector('#name').value)"})).await?;
    ensure!(evaluated == "你好 WebView", "async evaluation: {evaluated}");
    // This exact expression previously failed to parse in the synchronous
    // wrapper, then permanently quarantined the agent's entire tool runtime.
    let awaited = request(&session, Some(id), json!({"action":"evaluate","expression":"await new Promise(r => setTimeout(() => r('async-ok:' + (1 + 1)), 50))"})).await?;
    ensure!(awaited == "async-ok:2", "top-level await: {awaited}");
    for expression in [
        "Promise.reject(new Error('controlled rejection'))",
        "Promise.reject(null)",
        "(() => { throw undefined; })()",
    ] {
        let rejected: BrowserRequest = serde_json::from_value(
            json!({"tabId":id,"operation":{"action":"evaluate","expression":expression},"timeoutMs":1000}),
        )?;
        let error = session
            .execute(rejected, CancellationToken::new())
            .await
            .unwrap_err();
        ensure!(
            error.code == "page_error",
            "settled rejection must be a page error: {error}"
        );
    }
    ensure!(
        request(&session, Some(id), json!({"action":"evaluate","expression":"await Promise.resolve(42) // trailing comment"})).await? == 42,
        "evaluation must remain usable after rejected expressions"
    );
    request(
        &session,
        Some(id),
        json!({"action":"storage","mode":"set","key":"fixture","value":"stored"}),
    )
    .await?;
    ensure!(
        request(
            &session,
            Some(id),
            json!({"action":"storage","mode":"get","key":"fixture"})
        )
        .await?["value"]
            == "stored"
    );
    request(
        &session,
        Some(id),
        json!({"action":"navigate","url":format!("{origin}/two")}),
    )
    .await?;
    let stale = request(
        &session,
        Some(id),
        json!({"action":"click","locator":button}),
    )
    .await
    .unwrap_err();
    ensure!(
        stale.to_string().contains("stale_ref"),
        "stale references must fail: {stale}"
    );
    ensure!(
        request(
            &session,
            Some(id),
            json!({"action":"snapshot","format":"json"})
        )
        .await?["title"]
            == "Second"
    );
    request(&session, Some(id), json!({"action":"reload"})).await?;
    request(&session,Some(id),json!({"action":"evaluate","expression":"setTimeout(()=>document.querySelector('#status').textContent='later',120)"})).await?;
    request(&session, Some(id), json!({"action":"wait","text":"later"})).await?;
    println!("WebView smoke: text locators and wait deadlines");
    request(&session,None,json!({"action":"evaluate","expression":"(()=>{document.querySelector('#status').innerHTML='<span hidden>Loading...</span><span id=loading>Loading...</span>';setTimeout(()=>document.querySelector('#loading').hidden=true,180);return true})()"})).await?;
    let waited = request(
        &session,
        None,
        json!({"action":"wait","locator":"text=Loading...","state":"hidden","timeoutMs":15000}),
    )
    .await?;
    ensure!(waited["matched"] == true && waited["tabId"] == id);
    ensure!(
        request(
            &session,
            None,
            json!({"action":"evaluate","expression":"document.querySelector('#loading').hidden"})
        )
        .await?
            == true,
        "hidden duplicate must not mask visible text"
    );
    request(
        &session,
        None,
        json!({"action":"wait","locator":"text=Loading...","state":"hidden"}),
    )
    .await?;
    request(
        &session,
        None,
        json!({"action":"wait","locator":"text=Loading...","state":"attached"}),
    )
    .await?;
    let started = Instant::now();
    let error = request(
        &session,
        None,
        json!({"action":"wait","locator":"text=never-present","state":"visible","timeoutMs":150}),
    )
    .await
    .unwrap_err();
    ensure!(
        error.to_string().contains("timeout") && started.elapsed() < Duration::from_secs(2),
        "nested wait deadline must override outer 10s: {error}"
    );
    ensure!(
        request(
            &session,
            None,
            json!({"action":"evaluate","expression":"document.title"})
        )
        .await?
            == "Second",
        "condition timeout must preserve the live tab"
    );
    request(
        &session,
        Some(id),
        json!({"action":"navigate","url":format!("{origin}/strict")}),
    )
    .await?;
    request(
        &session,
        Some(id),
        json!({"action":"fill","locator":"#name","text":"strict page"}),
    )
    .await?;
    ensure!(
        request(
            &session,
            Some(id),
            json!({"action":"read","locator":"#name","format":"value"})
        )
        .await?["value"]
            == "strict page",
        "strict CSP must not prevent the native DOM port"
    );
    ensure!(
        request(&session, Some(id), json!({"action":"evaluate","expression":"await Promise.resolve(document.querySelector('#name').value)"})).await? == "strict page",
        "async evaluation must work without unsafe-eval under strict CSP"
    );
    println!("WebView smoke: navigation, stale refs, waiting and strict CSP passed");
    let lost = request(
        &session,
        None,
        json!({"action":"new_tab","url":"about:blank","active":false}),
    )
    .await?;
    let lost_id = lost["tabId"].as_str().context("lost job tabId")?;
    // Fault injection: lose the job record while its Promise remains pending.
    // The driver must end the page before allowing the next invocation.
    let pending: BrowserRequest = serde_json::from_value(json!({
        "tabId":lost_id,
        "operation":{"action":"evaluate","expression":"new Promise(() => { for (const key of Object.getOwnPropertyNames(globalThis)) { if (key.startsWith('__dolores_')) globalThis[key].jobs.clear(); } })"},
        "timeoutMs":1000
    }))?;
    let error = session
        .execute(pending, CancellationToken::new())
        .await
        .unwrap_err();
    ensure!(error.code == "outcome_unknown", "lost job outcome: {error}");
    ensure!(
        app.get_webview(&format!("browser-page-{lost_id}"))
            .is_none()
            && session.page_count() == 1,
        "unknown execution must close its page before returning"
    );
    ensure!(
        request(
            &session,
            Some(id),
            json!({"action":"snapshot","format":"json"})
        )
        .await
        .is_ok(),
        "an unknown page outcome must leave other pages usable"
    );
    println!("WebView smoke: lost evaluation joined page teardown, other pages remain usable");
    let isolated = host
        .open(
            temp.path().join("two"),
            CancellationToken::new(),
            Arc::new(|| {}),
        )
        .await?;
    ensure!(
        request(&isolated, None, json!({"action":"tabs"})).await?["tabs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    ensure!(
        request(
            &isolated,
            Some(id),
            json!({"action":"snapshot","format":"json"})
        )
        .await
        .unwrap_err()
        .to_string()
        .contains("tab_not_found")
    );
    let separate = request(
        &isolated,
        None,
        json!({"action":"new_tab","url":format!("{origin}/one")}),
    )
    .await?;
    ensure!(
        request(
            &isolated,
            separate["tabId"].as_str(),
            json!({"action":"storage","mode":"get","key":"fixture"})
        )
        .await?["value"]
            .is_null(),
        "root profiles must be isolated"
    );
    println!("WebView smoke: profile storage isolation passed, opening about:blank");
    let another = request(
        &session,
        None,
        json!({"action":"new_tab","url":"about:blank"}),
    )
    .await?;
    println!("WebView smoke: root isolation passed, cancelling a pending evaluation");
    let other_id = another["tabId"].as_str().unwrap();
    ensure!(
        app.get_webview(&format!("browser-page-{other_id}"))
            .context("second tab")?
            .window()
            .label()
            == existing_window.label(),
        "all root tabs must belong to the same native window"
    );
    existing_window.hide()?;
    request(&session, Some(other_id), json!({"action":"activate_tab"})).await?;
    ensure!(
        !existing_window.is_visible()?,
        "agent tab activation must not reveal the browser"
    );

    let cancel = CancellationToken::new();
    let operation: BrowserRequest = serde_json::from_value(
        json!({"tabId":other_id,"operation":{"action":"evaluate","expression":"new Promise(()=>{})"},"timeoutMs":1000}),
    )?;
    let worker = {
        let session = session.clone();
        let cancel = cancel.clone();
        tauri::async_runtime::spawn(async move { session.execute(operation, cancel).await })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    cancel.cancel();
    let error = worker.await?.unwrap_err();
    println!(
        "WebView smoke: cancelled evaluation settled as {}",
        error.code
    );
    ensure!(
        error.code == "outcome_unknown",
        "cancelled evaluation: {error}"
    );
    ensure!(
        app.get_webview(&format!("browser-page-{other_id}"))
            .is_none(),
        "cancelled evaluation must join the page close"
    );
    ensure!(
        app.get_webview(&format!("browser-page-{id}"))
            .context("original page")?
            .window()
            .label()
            == existing_window.label(),
        "new tabs must not create additional native windows"
    );
    // Explicit browser close must also cancel a pending script and settle native teardown.
    let pending: BrowserRequest = serde_json::from_value(
        json!({"tabId":id,"operation":{"action":"evaluate","expression":"new Promise(()=>{})"},"timeoutMs":10000}),
    )?;
    let worker = {
        let session = session.clone();
        tauri::async_runtime::spawn(async move {
            session.execute(pending, CancellationToken::new()).await
        })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    session.close_window().await?;
    ensure!(
        worker.await?.unwrap_err().code == "outcome_unknown",
        "manual close must not report a cancelled effect as safely unexecuted"
    );
    ensure!(
        !session.is_open()
            && session.page_count() == 0
            && app.get_window(existing_window.label()).is_none(),
        "explicit close must destroy the whole browser"
    );
    ensure!(
        changes.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        "browser lifecycle must publish invalidations"
    );
    session.show().await?;
    ensure!(
        session.is_open() && session.page_count() == 1,
        "the same session can reopen after an explicit close"
    );
    session.show().await?;
    ensure!(
        session.page_count() == 1,
        "repeated show must reuse the browser"
    );
    println!("WebView smoke: user close observed, closing root resources");
    isolated
        .close(Instant::now() + Duration::from_secs(3))
        .await?;
    session
        .close(Instant::now() + Duration::from_secs(3))
        .await?;
    fixture.abort();
    Ok(())
}
fn main() {
    dolores_sidecar_lib::configure_linux_window_backend();
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let outcome = Arc::new(Mutex::new(None));
    let result = outcome.clone();
    tauri::Builder::default()
        .setup(move |app| {
            tauri::WebviewWindowBuilder::new(
                app,
                "smoke-controller",
                tauri::WebviewUrl::External("about:blank".parse()?),
            )
            .visible(false)
            .build()?;
            let app = app.handle().clone();
            let result = result.clone();
            tauri::async_runtime::spawn(async move {
                let tested =
                    tokio::time::timeout(Duration::from_secs(60), scenario(app.clone())).await;
                *result.lock().unwrap() = Some(match tested {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(error)) => Err(format!("{error:#}")),
                    Err(error) => Err(error.to_string()),
                });
                let failed = match result.lock().unwrap().as_ref().unwrap() {
                    Ok(()) => {
                        println!("WebView browser integration passed");
                        false
                    }
                    Err(error) => {
                        eprintln!("WebView browser integration failed: {error}");
                        true
                    }
                };
                app.exit(i32::from(failed));
            });
            Ok(())
        })
        .run(context)
        .expect("run browser integration");
    match outcome.lock().unwrap().take().expect("integration result") {
        Ok(()) => println!("WebView browser integration passed"),
        Err(error) => {
            eprintln!("WebView browser integration failed: {error}");
            std::process::exit(1);
        }
    }
}
