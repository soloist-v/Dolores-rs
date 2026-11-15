use crate::{
    database::model::{McpClientPolicy, McpServerSpec},
    tools::ToolSchema,
};
use serde::Deserialize;
use serde_json::json;

pub const NAME: &str = "mcp";
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Action {
    List {
        query: Option<String>,
        offset: Option<usize>,
        limit: Option<usize>,
    },
    Register {
        id: String,
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        tags: Vec<String>,
        server: McpServerSpec,
        #[serde(default)]
        client: McpClientPolicy,
        tool_names: Option<Vec<String>>,
    },
    Load {
        server_id: String,
        tool_names: Option<Vec<String>>,
    },
    Unload {
        server_id: String,
        tool_names: Option<Vec<String>>,
    },
    Persist {
        server_id: String,
        revision: String,
    },
}

pub fn catalog_schema() -> ToolSchema {
    let mut server =
        serde_json::to_value(schemars::schema_for!(McpServerSpec)).expect("MCP schema");
    let definitions = server.as_object_mut().unwrap().remove("$defs");
    server.as_object_mut().unwrap().remove("$schema");
    let mut parameters = json!({
        "type":"object",
        "properties":{
            "action":{"type":"string","enum":["list","register","load","unload","persist"]},
            "query":{"type":"string","description":"Filter saved and temporary services by id, name, tags, description or discovered tool names."},
            "offset":{"type":"integer","minimum":0},
            "limit":{"type":"integer","minimum":1,"maximum":20,"default":10},
            "id":{"type":"string","description":"Stable path-safe service id. Use a new id for a different service; saved ids are never overwritten by register."},
            "name":{"type":"string"},
            "description":{"type":"string"},
            "tags":{"type":"array","items":{"type":"string"}},
            "server":server,
            "client":{"type":"object","properties":{"connect_timeout_ms":{"type":"integer","minimum":1},"request_timeout_ms":{"type":"integer","minimum":1}},"additionalProperties":false},
            "server_id":{"type":"string"},
            "tool_names":{"type":"array","items":{"type":"string"},"description":"Remote tool names. Omit to load/unload all. An empty register/load list activates only MCP resources."},
            "revision":{"type":"string","description":"Exact revision returned by register/list. Required for persist; changed configurations invalidate previous tests."}
        },
        "required":["action"],"additionalProperties":false
    });
    if let Some(definitions) = definitions {
        parameters["$defs"] = definitions;
    }
    ToolSchema {
        name: NAME.into(),
        description: "Manage MCP services for this Agent. list searches saved and temporary definitions without connecting. register takes id/name/server, connects a temporary definition and loads selected tools; no global configuration or credentials are saved. load loads a saved or locally registered service. unload changes only this Agent's view; descendants and frozen requests retain their existing instances. Changes affect the next model request. After successfully invoking a representative tool or reading a resource, use persist(server_id,revision) to explicitly save the exact tested configuration. persist keeps current tool names and connections. For HTTP bearer credentials use credential='env:VARIABLE' or an existing credential id; environment/runtime installation uses the existing installer and execute_script tools. Network discovery/installation is separate from this tool.".into(),
        parameters, strict: None,
    }
}
