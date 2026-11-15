use super::{Application, CoreService, core_service, format_command_error};
use base64::Engine;
use dolores_infra::installers::{RuntimeKind, adopt_environment};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Deserialize)]
struct PackageRequest {
    digest: String,
}
#[derive(Deserialize)]
struct IdRequest {
    id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportRequest {
    filename: String,
    data: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlanRequest {
    digest: String,
    inputs: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartRequest {
    plan_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdoptRequest {
    runtime: RuntimeKind,
    name: String,
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DefaultRequest {
    runtime: RuntimeKind,
    id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameRequest {
    id: String,
    name: String,
}

fn request<T: serde::de::DeserializeOwned>(parameters: Value) -> anyhow::Result<T> {
    Ok(serde_json::from_value(
        parameters
            .get("request")
            .cloned()
            .unwrap_or_else(|| json!({})),
    )?)
}

pub async fn installation_operation(
    state: &Application,
    operation: &str,
    parameters: Value,
) -> Result<Value, String> {
    let core = core_service(state).await.map_err(format_command_error)?;
    execute(core, operation, parameters)
        .await
        .map_err(format_command_error)
}

async fn execute(
    core: Arc<CoreService>,
    operation: &str,
    parameters: Value,
) -> anyhow::Result<Value> {
    let manager = core.installers();
    let store = manager.store();
    match operation {
        "installation_overview" => {
            let overview = manager.overview().await?;
            let mut icons = BTreeMap::new();
            for package in &overview.packages {
                if let Some(icon) = &package.manifest.icon {
                    let root = store.root.join("packages").join(&package.digest);
                    if let Some(value) = super::mcp::load_mcp_icon_data_url(&root, &root.join(icon))
                    {
                        icons.insert(package.digest.clone(), value);
                    }
                }
            }
            let mut value = serde_json::to_value(overview)?;
            value["icons"] = serde_json::to_value(icons)?;
            value["bundledRuntimes"] = serde_json::to_value(core.bundled_runtime_info()?)?;
            Ok(value)
        }
        "import_installer" => {
            let args: ImportRequest = request(parameters)?;
            if args.data.len() > 180 * 1024 * 1024 {
                anyhow::bail!("Installer archive exceeds 128 MiB")
            }
            let bytes = base64::engine::general_purpose::STANDARD.decode(args.data)?;
            Ok(serde_json::to_value(
                manager.import(&args.filename, bytes).await?,
            )?)
        }
        "delete_installer" => {
            let args: PackageRequest = request(parameters)?;
            store.remove_package(&args.digest).await?;
            Ok(Value::Null)
        }
        "plan_installation" => {
            let args: PlanRequest = request(parameters)?;
            Ok(serde_json::to_value(
                store.create_plan(&args.digest, args.inputs).await?,
            )?)
        }
        "start_installation" => {
            let args: StartRequest = request(parameters)?;
            Ok(serde_json::to_value(manager.start(&args.plan_id).await?)?)
        }
        "get_install_job" => {
            let args: IdRequest = request(parameters)?;
            Ok(serde_json::to_value(store.job(&args.id).await?)?)
        }
        "verify_installation" => {
            let args: IdRequest = request(parameters)?;
            Ok(serde_json::to_value(manager.verify(&args.id).await?)?)
        }
        "cancel_installation" => {
            let args: IdRequest = request(parameters)?;
            manager.cancel(&args.id).await?;
            Ok(Value::Null)
        }
        "abandon_installation" => {
            let args: IdRequest = request(parameters)?;
            store.abandon(&args.id).await?;
            Ok(Value::Null)
        }
        "adopt_environment" => {
            let args: AdoptRequest = request(parameters)?;
            Ok(serde_json::to_value(
                adopt_environment(store, args.runtime, &args.name, &args.path).await?,
            )?)
        }
        "set_default_environment" => {
            let args: DefaultRequest = request(parameters)?;
            store.set_default(args.runtime, &args.id).await?;
            Ok(Value::Null)
        }
        "delete_installed_resource" => {
            let args: IdRequest = request(parameters)?;
            store.remove_resource(&args.id).await?;
            Ok(Value::Null)
        }
        "rename_installed_resource" => {
            let args: RenameRequest = request(parameters)?;
            store.rename_resource(&args.id, &args.name).await?;
            Ok(Value::Null)
        }
        _ => anyhow::bail!("Unknown installation operation: {operation}"),
    }
}
