//! WASM owns semantic snapshots, reference identity, validation and actionability.
//! The browser adapter only collects DOM facts and invokes browser APIs.
use dolores_browser::{DomEngine, Operation, RawDocument, check_actionability, parse_key};
use wasm_bindgen::prelude::*;

fn error(error: impl ToString) -> JsValue {
    JsValue::from_str(&error.to_string())
}
fn result<T: serde::Serialize>(value: Result<T, dolores_browser::BrowserError>) -> String {
    match value {
        Ok(value) => serde_json::json!({"ok":true,"value":value}),
        Err(error) => serde_json::json!({"ok":false,"error":error}),
    }
    .to_string()
}

#[wasm_bindgen]
#[derive(Default)]
pub struct Engine {
    dom: DomEngine,
}

#[wasm_bindgen]
impl Engine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn validate(&self, operation: &str) -> Result<String, JsValue> {
        let operation: Operation = serde_json::from_str(operation).map_err(error)?;
        Ok(result(operation.validate().map(|_| operation)))
    }
    pub fn describe(&self, operation: &str) -> Result<String, JsValue> {
        let operation: Operation = serde_json::from_str(operation).map_err(error)?;
        Ok(result(operation.validate().map(|_| serde_json::json!({"readOnly":operation.read_only(),"needsTarget":operation.needs_target(),"capability":operation.capability()}))))
    }
    pub fn observe(&mut self, document: &str, operation: &str) -> Result<String, JsValue> {
        let document: RawDocument = serde_json::from_str(document).map_err(error)?;
        let operation: Operation = serde_json::from_str(operation).map_err(error)?;
        Ok(result(self.dom.observe(document, operation)))
    }
    pub fn prepare(&mut self, document_id: &str, operation: &str) -> Result<String, JsValue> {
        let operation: Operation = serde_json::from_str(operation).map_err(error)?;
        Ok(result(self.dom.prepare(document_id, operation)))
    }
    pub fn actionability(&self, state: &str) -> Result<String, JsValue> {
        Ok(result(check_actionability(
            serde_json::from_str(state).map_err(error)?,
        )))
    }
    pub fn key(&self, chord: &str) -> String {
        result(parse_key(chord))
    }
}
