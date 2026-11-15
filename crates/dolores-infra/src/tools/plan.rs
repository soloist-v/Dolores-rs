use super::{Implementation, Invocation, Scope, Tool};
use crate::model::{ModelCapabilities, ModelProfile, RigCompletionModel, tools::SearchMode};
use anyhow::{Result, bail};
use std::{collections::BTreeMap, sync::Arc};

/// An immutable binding for one model request, including execution location.
pub struct RequestPlan {
    scope: std::sync::Weak<Scope>,
    bindings: BTreeMap<String, Arc<Tool>>,
    mcp_bindings: Arc<BTreeMap<String, Arc<super::mcp::McpBinding>>>,
    declarations: Vec<rig_core::completion::ToolDefinition>,
    provider_declarations: Vec<rig_core::completion::ProviderToolDefinition>,
    unavailable: BTreeMap<String, String>,
    revision: u64,
    id: String,
    capabilities: ModelCapabilities,
}
impl Scope {
    pub fn prepare(
        self: &Arc<Self>,
        profile: &ModelProfile,
        target: &RigCompletionModel,
    ) -> Result<RequestPlan> {
        self.domain.check_open()?;
        let (tools, revision, mcp_bindings) = {
            let view = self.view.lock();
            (
                view.iter()
                    .map(|(_, tool)| tool.clone())
                    .collect::<Vec<_>>(),
                view.revision,
                view.mcp_bindings.clone(),
            )
        };
        let native_search = profile.capabilities.web_search != SearchMode::Local && tools.iter().any(|tool| {
            tool.metadata.available && self.check_authorized(tool.name()).is_ok()
                && profile.capabilities.supports(tool.required_model_capabilities())
                && matches!(&tool.implementation, Implementation::Provider(capability) if target.hosted_tool(capability).is_ok())
        });
        let mut plan = RequestPlan {
            scope: Arc::downgrade(self),
            id: uuid::Uuid::now_v7().to_string(),
            bindings: BTreeMap::new(),
            mcp_bindings,
            declarations: vec![],
            provider_declarations: vec![],
            unavailable: BTreeMap::new(),
            revision,
            capabilities: profile.capabilities.clone(),
        };
        for tool in tools {
            let reason = if !tool.metadata.available {
                Some("tool dependencies unavailable")
            } else if self.check_authorized(tool.name()).is_err() {
                Some("permission revoked")
            } else if !profile
                .capabilities
                .supports(tool.required_model_capabilities())
            {
                Some("model capabilities unsupported")
            } else if tool.name() == "websearch"
                && (native_search || profile.capabilities.web_search == SearchMode::Native)
            {
                Some("local search disabled by search mode")
            } else {
                None
            };
            if let Some(reason) = reason {
                plan.unavailable.insert(tool.name().into(), reason.into());
                continue;
            }
            match &tool.implementation {
                Implementation::Client {
                    contract:
                        super::ClientContract::Native {
                            protocol,
                            wire_name,
                            declaration,
                        },
                    ..
                } => {
                    if *protocol != target.api_protocol()
                        || !target.supports_native_tools()
                        || *protocol != crate::model::ApiProtocol::AnthropicMessages
                        || !matches!(
                            declaration.kind.as_str(),
                            "computer_20250124" | "bash_20250124" | "text_editor_20250124"
                        )
                    {
                        plan.unavailable.insert(
                            tool.name().into(),
                            "native client contract unsupported by target adapter".into(),
                        );
                        continue;
                    }
                    rig_core::message::ToolName::new(wire_name)?;
                    let mut declaration = declaration.clone();
                    declaration
                        .config
                        .insert("name".into(), wire_name.clone().into());
                    plan.provider_declarations.push(declaration);
                    plan.bindings.insert(wire_name.clone(), tool);
                }
                Implementation::Client { .. } => {
                    let schema = tool.schema();
                    let parameters = super::to_json_schema(&schema.parameters);
                    if parameters.get("type").and_then(serde_json::Value::as_str) != Some("object")
                    {
                        bail!(
                            "function tool arguments must have an object schema: {}",
                            tool.name()
                        )
                    }
                    plan.declarations
                        .push(rig_core::completion::ToolDefinition {
                            name: rig_core::message::ToolName::new(schema.name.clone())?,
                            description: schema.description,
                            parameters,
                            annotations: Default::default(),
                        });
                    plan.bindings.insert(schema.name, tool);
                }
                Implementation::Provider(capability) => {
                    if profile.capabilities.web_search == SearchMode::Local {
                        plan.unavailable.insert(
                            tool.name().into(),
                            "native search disabled by search mode".into(),
                        );
                        continue;
                    }
                    match target.hosted_tool(capability) {
                        Ok(declaration) => {
                            plan.provider_declarations.push(declaration);
                            plan.bindings.insert(tool.name().into(), tool);
                        }
                        Err(error) => {
                            plan.unavailable
                                .insert(tool.name().into(), error.to_string());
                        }
                    }
                }
            }
        }
        let mut names = std::collections::BTreeSet::new();
        for name in plan
            .declarations
            .iter()
            .map(|declaration| declaration.name.as_str())
            .chain(plan.provider_declarations.iter().map(|declaration| {
                declaration
                    .config
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&declaration.kind)
            }))
        {
            if !names.insert(name) {
                bail!("protocol tool name collision: {name}")
            }
        }
        let changed = {
            let mut unavailable = self.unavailable.lock();
            if *unavailable == plan.unavailable {
                false
            } else {
                *unavailable = plan.unavailable.clone();
                true
            }
        };
        if changed {
            self.domain.changed(Some(self.id.clone()));
        }
        if profile.capabilities.web_search == SearchMode::Native && !native_search {
            bail!(
                "native search is unavailable for this model, endpoint or scope; select Local or Auto"
            )
        }
        Ok(plan)
    }
}
impl RequestPlan {
    pub(crate) fn snapshot_bindings(
        &self,
    ) -> Vec<crate::storage::conversation::snapshots::ToolBinding> {
        self.bindings
            .iter()
            .map(
                |(wire, tool)| crate::storage::conversation::snapshots::ToolBinding {
                    wire_name: wire.clone(),
                    origin: tool.origin(),
                    schema: tool.schema(),
                    emoji: tool.emoji().to_string(),
                    icons: tool.icons().unwrap_or_default().to_vec(),
                    execution_site: if matches!(tool.implementation, Implementation::Provider(_)) {
                        "provider".into()
                    } else {
                        "client".into()
                    },
                },
            )
            .collect()
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn declarations(&self) -> &[rig_core::completion::ToolDefinition] {
        &self.declarations
    }
    pub fn provider_declarations(&self) -> &[rig_core::completion::ProviderToolDefinition] {
        &self.provider_declarations
    }
    pub fn unavailable(&self) -> &BTreeMap<String, String> {
        &self.unavailable
    }
    pub(crate) fn provider_bindings(&self) -> impl Iterator<Item = &Arc<Tool>> {
        self.bindings
            .values()
            .filter(|tool| matches!(tool.implementation, Implementation::Provider(_)))
    }
    pub fn get(&self, name: &str) -> Option<&Arc<Tool>> {
        self.bindings.get(name)
    }
    pub fn has_provider_execution(&self) -> bool {
        self.bindings
            .values()
            .any(|tool| matches!(tool.implementation, Implementation::Provider(_)))
    }
    pub(crate) async fn leases(&self) -> Result<Vec<super::resource::ErasedLease>> {
        let mut resources = BTreeMap::new();
        for tool in self
            .bindings
            .values()
            .filter(|tool| matches!(tool.implementation, Implementation::Provider(_)))
        {
            for resource in &tool.resources {
                resources.insert(resource.id(), resource.clone());
            }
        }
        let mut leases = vec![];
        for resource in resources.values() {
            leases.push(resource.clone().acquire_erased().await?);
        }
        Ok(leases)
    }
    pub async fn dispatch(
        &self,
        name: &str,
        mut call: Invocation,
        args: serde_json::Value,
    ) -> Result<super::ToolOutput> {
        if !self
            .scope
            .upgrade()
            .is_some_and(|scope| Arc::ptr_eq(&scope, &call.scope))
        {
            bail!("request plan belongs to a different scope")
        }
        let tool = self
            .bindings
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::Error::from(super::RuntimeError::NotExposed(name.into())))?;
        if matches!(tool.implementation, Implementation::Provider(_)) {
            bail!("provider capability cannot enter the client dispatcher: {name}")
        }
        if let Implementation::Client { executor, .. } = &tool.implementation {
            let required = executor.required_capabilities(&args);
            if !self.capabilities.supports(&required) {
                bail!(
                    "This tool action requires model capabilities not enabled for the selected model: {}. Use a supported action or switch models",
                    serde_json::to_string(&required)?
                );
            }
        }
        call.mcp_bindings = self.mcp_bindings.clone();
        call.request_id = self.id.clone();
        call.agent_id = call.scope.id.clone();
        call.tool_name = tool.name().into();
        call.binding = Some(tool.clone());
        let domain = call.scope.domain.clone();
        domain.dispatch(tool, call, args).await
    }
}
