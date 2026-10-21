//! Browser diagnostics use the server's log directory, with bounded disk usage.
use crate::runtime::Application;
use serde_json::Value;
use tokio::{io::AsyncWriteExt, sync::Mutex};
static WRITE_LOCK: Mutex<()> = Mutex::const_new(());
pub async fn report(state: &Application, parameters: Value) -> Result<Value, String> {
    let report = parameters.get("report").ok_or("report is required")?;
    let mut line = serde_json::to_vec(report).map_err(|error| error.to_string())?;
    if line.len() > 64 * 1024 {
        return Err("Frontend diagnostic is too large".into());
    }
    line.push(b'\n');
    let service = state.core().await.map_err(|error| error.to_string())?;
    let settings = crate::api::load_desktop_settings()
        .await
        .map_err(|error| error.to_string())?;
    let root = crate::api::log_directory_from_settings(&settings, &service.data_home_root().await);
    let _guard = WRITE_LOCK.lock().await;
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|error| error.to_string())?;
    let path = root.join("frontend-errors.jsonl");
    if tokio::fs::metadata(&path)
        .await
        .is_ok_and(|metadata| metadata.len() + line.len() as u64 > 2 * 1024 * 1024)
    {
        let _ = tokio::fs::remove_file(root.join("frontend-errors.previous.jsonl")).await;
        tokio::fs::rename(&path, root.join("frontend-errors.previous.jsonl"))
            .await
            .map_err(|error| error.to_string())?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await
        .map_err(|error| error.to_string())?;
    file.write_all(&line)
        .await
        .map_err(|error| error.to_string())?;
    Ok(Value::Null)
}
