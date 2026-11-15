//! Native evaluation returns plain JSON; Promise results are polled explicitly
//! because WebView2 does not await them in evaluate-script callbacks.
use serde_json::{Value, json};

pub fn bootstrap(key: &str) -> String {
    let source = dolores_browser::DOM_PORT_SCRIPT.replace("export function", "function");
    format!(
        "(() => {{ {source}; Object.defineProperty(globalThis, {}, {{value: {{port:createDomPort(), jobs:new Map()}}}}); }})();",
        json!(key)
    )
}
pub fn guard(expression: &str) -> String {
    format!(
        r#"(() => {{ try {{
        const output = ({expression});
        const encoded = JSON.stringify({{ok:true,value:output ?? null}});
        if (encoded.length > 5*1024*1024) throw Object.assign(new Error('Browser result exceeds 5 MiB'),{{code:'result_too_large'}});
        return JSON.parse(encoded);
    }} catch(error) {{ return {{ok:false,error:{{code:error?.code ?? 'page_error',message:String(error?.message ?? error).slice(0,2000)}}}}; }} }})()"#
    )
}
pub fn info(key: &str) -> String {
    format!(
        "({{documentId:globalThis[{}]?.port.documentId, url:location.href, title:document.title, ready:document.readyState}})",
        json!(key)
    )
}
pub fn call(key: &str, method: &str, arguments: Value, document: Option<&str>) -> String {
    format!(
        r#"(() => {{ const state = globalThis[{}];
        if (!state) throw Object.assign(new Error('Document is loading'),{{code:'document_loading'}});
        const expected = {};
        if (expected && state.port.documentId !== expected) throw Object.assign(new Error('Document changed; take a fresh snapshot'),{{code:'stale_ref'}});
        return state.port[{}](...{});
    }})()"#,
        json!(key),
        json!(document),
        json!(method),
        arguments
    )
}
pub fn start_evaluation(key: &str, job: &str, expression: &str) -> String {
    let encode = guard("value");
    format!(
        r#"(() => {{ const jobs = globalThis[{}].jobs; const job = {{pending:true}}; jobs.set({},job);
        Promise.resolve().then(async () => (
{expression}
        )).then(value => {{job.result = {encode}; job.pending=false;}}, error => {{job.result={{ok:false,error:{{code:'page_error',message:String(error?.message ?? error).slice(0,2000)}}}};job.pending=false;}});
        return {{started:true}};
    }})()"#,
        json!(key),
        json!(job)
    )
}
pub fn evaluation_result(key: &str, job: &str) -> String {
    format!(
        r#"(() => {{ const jobs = globalThis[{}]?.jobs; const job = jobs?.get({});
        if (!job) throw Object.assign(new Error('Evaluation document was replaced'),{{code:'outcome_unknown'}});
        if (job.pending) return {{pending:true}};
        jobs.delete({}); return {{pending:false,result:job.result}};
    }})()"#,
        json!(key),
        json!(job),
        json!(job)
    )
}
