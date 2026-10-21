use super::*;
use dolores_infra::node::{NodeEnvironment, NodeEnvironmentSource, NodeEnvironmentStore};

static NODE_INSTALL_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnvironmentStatus {
    #[serde(flatten)]
    environment: NodeEnvironment,
    resolved_path: String,
    available: bool,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeEnvironmentsOverview {
    default_id: Option<String>,
    items: Vec<NodeEnvironmentStatus>,
    default_install_directory: String,
}

async fn environment_store(
    state: &Application,
) -> Result<(Arc<CoreService>, NodeEnvironmentStore), String> {
    let service = core_service(state).await.map_err(format_command_error)?;
    let store = NodeEnvironmentStore::new(
        service.data_home_root().await,
        current_exe_dir().map_err(format_command_error)?,
    );
    Ok((service, store))
}

pub async fn list_node_environments(
    state: &Application,
) -> Result<NodeEnvironmentsOverview, String> {
    let (_, store) = environment_store(state).await?;
    tokio::task::spawn_blocking(move || overview(&store))
        .await
        .map_err(|error| error.to_string())?
        .map_err(format_command_error)
}

fn overview(store: &NodeEnvironmentStore) -> anyhow::Result<NodeEnvironmentsOverview> {
    let settings = store.load()?;
    let items = settings
        .items
        .into_iter()
        .map(|environment| {
            let path = store.resolve_path(&environment.path);
            let error = fnm::node_runtime_paths(&path)
                .err()
                .map(|error| error.to_string());
            NodeEnvironmentStatus {
                environment,
                resolved_path: display_path(path),
                available: error.is_none(),
                error,
            }
        })
        .collect();
    Ok(NodeEnvironmentsOverview {
        default_id: settings.default_id,
        items,
        default_install_directory: store.default_install_directory(),
    })
}

pub async fn save_node_environment(
    state: &Application,
    request: SaveNodeEnvironmentRequest,
) -> Result<(), String> {
    let (service, store) = environment_store(state).await?;
    tokio::task::spawn_blocking(move || {
        store.save_existing(request.id.as_deref(), &request.name, &request.path)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(format_command_error)?;
    environment_changed(state, &service);
    Ok(())
}

pub async fn set_default_node_environment(
    state: &Application,
    request: NodeEnvironmentIdRequest,
) -> Result<(), String> {
    let (service, store) = environment_store(state).await?;
    tokio::task::spawn_blocking(move || store.set_default(&request.id))
        .await
        .map_err(|error| error.to_string())?
        .map_err(format_command_error)?;
    environment_changed(state, &service);
    Ok(())
}

pub async fn delete_node_environment(
    state: &Application,
    request: NodeEnvironmentIdRequest,
) -> Result<(), String> {
    let (service, store) = environment_store(state).await?;
    tokio::task::spawn_blocking(move || store.remove(&request.id))
        .await
        .map_err(|error| error.to_string())?
        .map_err(format_command_error)?;
    environment_changed(state, &service);
    Ok(())
}

pub async fn install_node_environment(
    state: &Application,
    request: InstallNodeEnvironmentRequest,
) -> Result<(), String> {
    let _guard = NODE_INSTALL_LOCK.lock().await;
    let (service, store) = environment_store(state).await?;
    let app = state.events.clone();
    let request_id = request.request_id;
    let app_for_progress = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        store.validate_name(None, &request.name)?;
        if request.target_directory.trim().is_empty() {
            bail!("Node.js installation directory is required");
        }
        let target = store.resolve_path(&request.target_directory);
        let runtime = fnm::install_latest_node(InstallNodeOptions::new(target), |event| {
            emit_node_install_progress(&app_for_progress, request_id, event);
        })?;
        store.register(
            None,
            &request.name,
            runtime,
            NodeEnvironmentSource::Installed,
        )?;
        Ok::<_, anyhow::Error>(())
    })
    .await
    .map_err(|error| format!("Node.js installation task failed: {error}"))?;
    if let Err(error) = result {
        emit_node_install_progress(
            &app,
            request_id,
            NodeInstallEvent {
                stage: NodeInstallStage::Failed,
                message: error.to_string(),
                downloaded_bytes: None,
                total_bytes: None,
            },
        );
        return Err(format_command_error(error));
    }
    environment_changed(state, &service);
    Ok(())
}

fn environment_changed(state: &Application, service: &CoreService) {
    service.refresh_mcp_catalog();
    emit_data_changed(&state.events, DataChangedEvent::NodeEnvironments);
}
