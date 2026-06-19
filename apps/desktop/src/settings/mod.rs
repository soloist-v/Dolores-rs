use crate::config_editor::{
    config_add_list_item, config_list, config_model_id, config_remove_list_item, config_set_list,
    config_set_number_text, config_string, config_update_list_item, config_with_model_id,
    config_with_no_model,
};
use crate::services::{desktop_config_path_to_absolute, desktop_path_to_config_string};
use dioxus::prelude::*;
use dolores_core::model::provider_templates::{
    builtin_provider_templates, provider_base_url_template, provider_template,
};
use dolores_core::model::{ModelModalities, ModelModality};
use rfd::FileDialog;

#[derive(Clone)]
pub struct SettingsSaveRequest {
    pub data_home: String,
    pub log_dir: String,
    pub global_stop_hotkey: String,
    pub config_yaml: String,
}

#[derive(Clone, PartialEq)]
pub struct ProviderRow {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub key: String,
}

#[derive(Clone)]
pub struct ProviderDraft {
    pub id: Option<String>,
    pub name: String,
    pub base_url: String,
    pub key: String,
    pub models: Vec<ModelDraft>,
}

#[derive(Clone, PartialEq)]
pub struct ModelRow {
    pub id: String,
    pub provider_id: String,
    pub provider_name: String,
    pub name: String,
    pub api_model: String,
    pub modalities: ModelModalities,
    pub base_url: String,
    pub key: String,
    pub is_default: bool,
    pub max_retries: usize,
    pub max_context_tokens: usize,
    pub max_completion_tokens: usize,
    pub parallel_tool_calls: Option<bool>,
}

#[derive(Clone)]
pub struct ModelDraft {
    pub id: Option<String>,
    pub provider_id: Option<String>,
    pub name: String,
    pub api_model: String,
    pub modalities: ModelModalities,
    pub is_default: bool,
    pub max_retries: String,
    pub max_context_tokens: String,
    pub max_completion_tokens: String,
    pub parallel_tool_calls: bool,
}

#[derive(Clone, PartialEq)]
pub struct McpServerRow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub transport: String,
    pub command: String,
    pub args: String,
    pub cwd: String,
    pub env_json: String,
    pub url: String,
    pub headers_json: String,
    pub auth: String,
    pub timeout_ms: String,
    pub connect_timeout_ms: String,
    pub tools_include: String,
    pub tools_exclude: String,
}

#[derive(Clone)]
pub struct McpServerDraft {
    pub id: Option<String>,
    pub previous_name: String,
    pub name: String,
    pub enabled: bool,
    pub transport: String,
    pub command: String,
    pub args: String,
    pub cwd: String,
    pub env_json: String,
    pub url: String,
    pub headers_json: String,
    pub auth: String,
    pub timeout_ms: String,
    pub connect_timeout_ms: String,
    pub tools_include: String,
    pub tools_exclude: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPanelKind {
    Desktop,
    Models,
    Mcp,
    Config,
}

impl SettingsPanelKind {
    fn title(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Models => "Models",
            Self::Mcp => "MCP Servers",
            Self::Config => "Config",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Desktop => "Configure desktop storage, logs, and hotkeys.",
            Self::Models => "Manage providers and the models under each provider.",
            Self::Mcp => "Manage local MCP server definitions and active config references.",
            Self::Config => "Edit config.yaml and choose models from the database.",
        }
    }
}

#[component]
pub fn SettingsMenu(
    on_select: EventHandler<SettingsPanelKind>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        div { class: "settings-popover",
            button {
                class: "settings-popover-item",
                onclick: move |_| {
                    on_select.call(SettingsPanelKind::Desktop);
                    on_close.call(());
                },
                span { "Desktop" }
                small { "Storage, logs, and hotkeys" }
            }
            button {
                class: "settings-popover-item",
                onclick: move |_| {
                    on_select.call(SettingsPanelKind::Models);
                    on_close.call(());
                },
                span { "Model management" }
                small { "Providers and model ids" }
            }
            button {
                class: "settings-popover-item",
                onclick: move |_| {
                    on_select.call(SettingsPanelKind::Mcp);
                    on_close.call(());
                },
                span { "MCP Servers" }
                small { "External tool servers" }
            }
            button {
                class: "settings-popover-item",
                onclick: move |_| {
                    on_select.call(SettingsPanelKind::Config);
                    on_close.call(());
                },
                span { "Config" }
                small { "Agent and tools" }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
pub fn SettingsPanel(
    kind: SettingsPanelKind,
    data_home_input: Signal<String>,
    log_dir_input: Signal<String>,
    global_stop_hotkey_input: Signal<String>,
    config_yaml_input: Signal<String>,
    provider_rows: Signal<Vec<ProviderRow>>,
    selected_provider_id: Signal<String>,
    expanded_provider_id: Signal<String>,
    provider_name_input: Signal<String>,
    provider_base_url_input: Signal<String>,
    provider_key_input: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_modalities: Signal<ModelModalities>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    mcp_server_rows: Signal<Vec<McpServerRow>>,
    selected_mcp_server_id: Signal<String>,
    mcp_name_input: Signal<String>,
    mcp_enabled_input: Signal<bool>,
    mcp_transport_input: Signal<String>,
    mcp_command_input: Signal<String>,
    mcp_args_input: Signal<String>,
    mcp_cwd_input: Signal<String>,
    mcp_env_json_input: Signal<String>,
    mcp_url_input: Signal<String>,
    mcp_headers_json_input: Signal<String>,
    mcp_auth_input: Signal<String>,
    mcp_timeout_ms_input: Signal<String>,
    mcp_connect_timeout_ms_input: Signal<String>,
    mcp_tools_include_input: Signal<String>,
    mcp_tools_exclude_input: Signal<String>,
    current_data_home: String,
    on_close: EventHandler<()>,
    on_refresh_providers: EventHandler<()>,
    on_refresh_models: EventHandler<()>,
    on_refresh_mcp_servers: EventHandler<()>,
    on_add_provider: EventHandler<ProviderDraft>,
    on_add_model: EventHandler<ModelDraft>,
    on_save_mcp_server: EventHandler<McpServerDraft>,
    on_delete_mcp_server: EventHandler<String>,
    on_delete_model: EventHandler<String>,
    on_delete_provider: EventHandler<String>,
    on_save: EventHandler<SettingsSaveRequest>,
) -> Element {
    rsx! {
        div { class: "fixed inset-0 z-50 flex items-center justify-center bg-[var(--overlay)] px-4",
            div { class: "settings-dialog settings-panel w-full",
                div { class: "flex items-start justify-between gap-4",
                    div {
                        div { class: "settings-panel-title", "{kind.title()}" }
                        div { class: "settings-panel-subtitle", "{kind.subtitle()}" }
                    }
                    button {
                        class: "settings-close-button",
                        onclick: move |_| on_close.call(()),
                        "×"
                    }
                }

                match kind {
                    SettingsPanelKind::Desktop => rsx! {
                        DesktopSettings {
                            data_home_input,
                            log_dir_input,
                            global_stop_hotkey_input,
                            current_data_home,
                        }
                    },
                    SettingsPanelKind::Models => rsx! {
                        ModelSettings {
                            provider_rows,
                            selected_provider_id,
                            expanded_provider_id,
                            provider_name_input,
                            provider_base_url_input,
                            provider_key_input,
                            model_rows,
                            selected_model_id,
                            model_provider_id,
                            model_name_input,
                            model_api_model_input,
                            model_modalities,
                            model_max_retries_input,
                            model_max_context_tokens_input,
                            model_max_completion_tokens_input,
                            model_parallel_tool_calls,
                            model_is_default,
                            on_refresh_providers,
                            on_refresh_models,
                            on_add_provider,
                            on_add_model,
                            on_delete_model,
                            on_delete_provider,
                        }
                    },
                    SettingsPanelKind::Mcp => rsx! {
                        McpSettings {
                            config_yaml_input,
                            mcp_server_rows,
                            selected_mcp_server_id,
                            mcp_name_input,
                            mcp_enabled_input,
                            mcp_transport_input,
                            mcp_command_input,
                            mcp_args_input,
                            mcp_cwd_input,
                            mcp_env_json_input,
                            mcp_url_input,
                            mcp_headers_json_input,
                            mcp_auth_input,
                            mcp_timeout_ms_input,
                            mcp_connect_timeout_ms_input,
                            mcp_tools_include_input,
                            mcp_tools_exclude_input,
                            on_refresh_mcp_servers,
                            on_save_mcp_server,
                            on_delete_mcp_server,
                        }
                    },
                    SettingsPanelKind::Config => rsx! {
                        ConfigSettings {
                            config_yaml_input,
                            model_rows,
                        }
                    },
                }

                div { class: "mt-5 flex justify-end gap-2",
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| on_close.call(()),
                        "Cancel"
                    }
                    button {
                        class: "settings-primary-button",
                        onclick: move |_| {
                            on_save.call(SettingsSaveRequest {
                                data_home: data_home_input(),
                                log_dir: log_dir_input(),
                                global_stop_hotkey: global_stop_hotkey_input(),
                                config_yaml: config_yaml_input(),
                            });
                        },
                        "Save"
                    }
                }
            }
        }
    }
}

#[component]
fn DesktopSettings(
    data_home_input: Signal<String>,
    log_dir_input: Signal<String>,
    global_stop_hotkey_input: Signal<String>,
    current_data_home: String,
) -> Element {
    rsx! {
        div { class: "mt-5 space-y-5",
            div { class: "space-y-2",
                label { class: "settings-field-label", "Data home" }
                div { class: "grid grid-cols-[minmax(0,1fr)_auto] gap-2",
                    input {
                        class: "settings-input",
                        value: "{data_home_input()}",
                        oninput: move |event| data_home_input.set(event.value()),
                    }
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| {
                            if let Some(path) = choose_directory(data_home_input()) {
                                data_home_input.set(path);
                            }
                        },
                        "Browse"
                    }
                }
                div { class: "settings-muted-text", "Current: {current_data_home}" }
            }
            div { class: "space-y-2",
                label { class: "settings-field-label", "Log directory" }
                div { class: "grid grid-cols-[minmax(0,1fr)_auto] gap-2",
                    input {
                        class: "settings-input",
                        value: "{log_dir_input()}",
                        oninput: move |event| log_dir_input.set(event.value()),
                    }
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| {
                            if let Some(path) = choose_directory(log_dir_input()) {
                                log_dir_input.set(path);
                            }
                        },
                        "Browse"
                    }
                }
                div { class: "settings-muted-text", "Info logs are written here after restart." }
            }
            label { class: "settings-field settings-field-wide",
                span { "Global stop hotkey" }
                input {
                    class: "settings-input",
                    value: "{global_stop_hotkey_input()}",
                    placeholder: "Ctrl+Alt+Esc",
                    oninput: move |event| global_stop_hotkey_input.set(event.value()),
                }
                div { class: "settings-muted-text", "Used to stop the current task while Dolores is running in the background. Restart Dolores after changing it." }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ModelSettings(
    provider_rows: Signal<Vec<ProviderRow>>,
    selected_provider_id: Signal<String>,
    expanded_provider_id: Signal<String>,
    provider_name_input: Signal<String>,
    provider_base_url_input: Signal<String>,
    provider_key_input: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_modalities: Signal<ModelModalities>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    on_refresh_providers: EventHandler<()>,
    on_refresh_models: EventHandler<()>,
    on_add_provider: EventHandler<ProviderDraft>,
    on_add_model: EventHandler<ModelDraft>,
    on_delete_model: EventHandler<String>,
    on_delete_provider: EventHandler<String>,
) -> Element {
    let mut provider_modal_open = use_signal(|| false);
    let model_modal_open = use_signal(|| false);

    rsx! {
        div { class: "mt-5 space-y-4",
            div { class: "flex items-center justify-between gap-3",
                label { class: "settings-field-label", "Providers" }
                div { class: "flex items-center gap-2",
                    button {
                        class: "settings-outline-button px-3 py-1.5 text-xs",
                        onclick: move |_| {
                            on_refresh_providers.call(());
                            on_refresh_models.call(());
                        },
                        "Refresh"
                    }
                    button {
                        class: "settings-outline-button px-3 py-1.5 text-xs",
                        onclick: move |_| {
                            selected_provider_id.set(String::new());
                            provider_name_input.set(String::new());
                            provider_base_url_input.set(String::new());
                            provider_key_input.set(String::new());
                            selected_model_id.set(String::new());
                            model_provider_id.set(String::new());
                            provider_modal_open.set(true);
                        },
                        "Add provider"
                    }
                }
            }

            div { class: "settings-provider-accordion-list",
                if provider_rows().is_empty() {
                    div { class: "settings-provider-empty", "No providers yet. Add one to get started." }
                }
                for provider in provider_rows().iter().cloned() {
                    ProviderAccordionItem {
                        provider,
                        expanded_provider_id,
                        selected_provider_id,
                        provider_name_input,
                        provider_base_url_input,
                        provider_key_input,
                        model_rows,
                        selected_model_id,
                        model_provider_id,
                        model_name_input,
                        model_api_model_input,
                        model_modalities,
                        model_max_retries_input,
                        model_max_context_tokens_input,
                        model_max_completion_tokens_input,
                        model_parallel_tool_calls,
                        model_is_default,
                        provider_modal_open,
                        model_modal_open,
                        on_delete_model,
                        on_delete_provider,
                    }
                }
            }

            if provider_modal_open() {
                ProviderEditorModal {
                    provider_modal_open,
                    selected_provider_id,
                    provider_name_input,
                    provider_base_url_input,
                    provider_key_input,
                    on_add_provider,
                }
            }

            if model_modal_open() {
                ModelEditorModal {
                    model_modal_open,
                    selected_model_id,
                    model_provider_id,
                    model_name_input,
                    model_api_model_input,
                    model_modalities,
                    model_max_retries_input,
                    model_max_context_tokens_input,
                    model_max_completion_tokens_input,
                    model_parallel_tool_calls,
                    model_is_default,
                    on_add_model,
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ProviderAccordionItem(
    provider: ProviderRow,
    expanded_provider_id: Signal<String>,
    selected_provider_id: Signal<String>,
    provider_name_input: Signal<String>,
    provider_base_url_input: Signal<String>,
    provider_key_input: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_modalities: Signal<ModelModalities>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    provider_modal_open: Signal<bool>,
    model_modal_open: Signal<bool>,
    on_delete_model: EventHandler<String>,
    on_delete_provider: EventHandler<String>,
) -> Element {
    let provider_id = provider.id.clone();
    let provider_name = provider.name.clone();
    let provider_base_url = provider.base_url.clone();
    let expanded = expanded_provider_id() == provider_id;
    let model_count = model_rows()
        .iter()
        .filter(|model| model.provider_id == provider_id)
        .count();
    let provider_models = model_rows()
        .iter()
        .filter(|model| model.provider_id == provider_id)
        .cloned()
        .collect::<Vec<_>>();

    rsx! {
        div { class: if expanded { "settings-provider-accordion is-expanded" } else { "settings-provider-accordion" },
            div { class: "settings-provider-header",
                button {
                    class: "settings-provider-expand",
                    onclick: {
                        let provider_id = provider_id.clone();
                        move |_| {
                            if expanded {
                                expanded_provider_id.set(String::new());
                            } else {
                                expanded_provider_id.set(provider_id.clone());
                            }
                        }
                    },
                    span { class: "settings-provider-chevron", if expanded { "▾" } else { "▸" } }
                    div { class: "min-w-0 flex-1 text-left",
                        div { class: "truncate text-sm font-medium text-[var(--text-strong)]", "{provider.name}" }
                        div { class: "truncate settings-muted-text", "{provider.base_url}" }
                    }
                    span { class: "settings-provider-count", "{model_count} models" }
                }
                div { class: "settings-item-actions",
                    button {
                        class: "settings-item-action-button",
                        onclick: {
                            let provider_id = provider_id.clone();
                            let provider_name = provider_name.clone();
                            let provider_base_url = provider_base_url.clone();
                            let provider_key = provider.key.clone();
                            move |_| {
                                selected_provider_id.set(provider_id.clone());
                                provider_name_input.set(provider_name.clone());
                                provider_base_url_input.set(provider_base_url.clone());
                                provider_key_input.set(provider_key.clone());
                                provider_modal_open.set(true);
                            }
                        },
                        "Edit"
                    }
                    button {
                        class: "settings-item-action-button is-danger",
                        onclick: {
                            let provider_id = provider_id.clone();
                            move |_| on_delete_provider.call(provider_id.clone())
                        },
                        "Delete"
                    }
                }
            }
            if expanded {
                div { class: "settings-provider-panel",
                    div { class: "settings-provider-panel-toolbar",
                        div { class: "settings-provider-panel-title", "Models" }
                        button {
                            class: "settings-item-action-button",
                            onclick: {
                                let provider_id = provider_id.clone();
                                move |_| {
                                    model_provider_id.set(provider_id.clone());
                                    reset_model_form(
                                        &provider_id,
                                        &model_rows(),
                                        selected_model_id,
                                        model_name_input,
                                        model_api_model_input,
                                        model_modalities,
                                        model_max_retries_input,
                                        model_max_context_tokens_input,
                                        model_max_completion_tokens_input,
                                        model_parallel_tool_calls,
                                        model_is_default,
                                    );
                                    model_modal_open.set(true);
                                }
                            },
                            "Add model"
                        }
                    }
                    div { class: "settings-model-list",
                        if provider_models.is_empty() {
                            div { class: "text-sm text-[var(--text-muted)]", "No models for this provider yet." }
                        }
                        for model in provider_models {
                            ModelListItem {
                                model,
                                selected_model_id,
                                model_provider_id,
                                model_name_input,
                                model_api_model_input,
                                model_modalities,
                                model_max_retries_input,
                                model_max_context_tokens_input,
                                model_max_completion_tokens_input,
                                model_parallel_tool_calls,
                                model_is_default,
                                model_modal_open,
                                on_delete_model,
                            }
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ProviderEditorModal(
    mut provider_modal_open: Signal<bool>,
    selected_provider_id: Signal<String>,
    provider_name_input: Signal<String>,
    provider_base_url_input: Signal<String>,
    provider_key_input: Signal<String>,
    on_add_provider: EventHandler<ProviderDraft>,
) -> Element {
    let editing = !selected_provider_id().trim().is_empty();
    let mut selected_template_id = use_signal(String::new);
    let mut selected_template_base_url_id = use_signal(String::new);
    let mut import_template_models = use_signal(|| true);

    rsx! {
        div { class: "settings-nested-modal-backdrop",
            div { class: "settings-nested-modal",
                div { class: "settings-nested-modal-header",
                    div { class: "text-base font-semibold text-[var(--text-strong)]",
                        if editing { "Edit provider" } else { "Add provider" }
                    }
                    button {
                        class: "settings-icon-button",
                        onclick: move |_| provider_modal_open.set(false),
                        "×"
                    }
                }
                div { class: "settings-model-form",
                    if !editing {
                        select {
                            class: "settings-input settings-field-wide",
                            value: "{selected_template_id()}",
                            onchange: move |event| {
                                let template_id = event.value();
                                selected_template_id.set(template_id.clone());
                                if let Some(template) = provider_template(&template_id) {
                                    provider_name_input.set(template.name.to_string());
                                    if let Some(base_url) = template.base_urls.first() {
                                        selected_template_base_url_id.set(base_url.id.to_string());
                                        provider_base_url_input.set(base_url.base_url.to_string());
                                    }
                                } else {
                                    selected_template_base_url_id.set(String::new());
                                }
                            },
                            option { value: "", "Custom provider" }
                            for template in builtin_provider_templates() {
                                option { value: "{template.id}", "{template.name}" }
                            }
                        }
                        if let Some(template) = provider_template(&selected_template_id()) {
                            {
                                let selected_base_url_id =
                                    effective_template_base_url_id(template.id, &selected_template_base_url_id());
                                rsx! {
                                    select {
                                        class: "settings-input settings-field-wide",
                                        value: "{selected_base_url_id}",
                                        onchange: move |event| {
                                            let base_url_id = event.value();
                                            selected_template_base_url_id.set(base_url_id.clone());
                                            if let Some(base_url) = provider_base_url_template(&selected_template_id(), &base_url_id) {
                                                provider_base_url_input.set(base_url.base_url.to_string());
                                            }
                                        },
                                        for base_url in template.base_urls {
                                            option { value: "{base_url.id}", "{base_url.label} · {base_url.base_url}" }
                                        }
                                    }
                                }
                            }
                            if !template.models.is_empty() {
                                label { class: "settings-checkbox settings-field-wide",
                                    input {
                                        r#type: "checkbox",
                                        checked: import_template_models(),
                                        onchange: move |event| import_template_models.set(event.checked()),
                                    }
                                    span { "Import template models" }
                                }
                            }
                        }
                    }
                    input {
                        class: "settings-input",
                        value: "{provider_name_input()}",
                        placeholder: "Provider name",
                        oninput: move |event| provider_name_input.set(event.value()),
                    }
                    input {
                        class: "settings-input",
                        value: "{provider_base_url_input()}",
                        placeholder: "Provider base URL",
                        oninput: move |event| provider_base_url_input.set(event.value()),
                    }
                    input {
                        class: "settings-input settings-field-wide",
                        value: "{provider_key_input()}",
                        placeholder: "Provider API key",
                        oninput: move |event| provider_key_input.set(event.value()),
                    }
                }
                div { class: "settings-nested-modal-footer",
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| provider_modal_open.set(false),
                        "Cancel"
                    }
                    button {
                        class: "settings-primary-button",
                        onclick: move |_| {
                            let base_url = provider_template_base_url_or_input(
                                &selected_template_id(),
                                &selected_template_base_url_id(),
                                &provider_base_url_input(),
                            );
                            on_add_provider.call(ProviderDraft {
                                id: (!selected_provider_id().trim().is_empty())
                                    .then_some(selected_provider_id()),
                                name: provider_name_input(),
                                base_url,
                                key: provider_key_input(),
                                models: if !editing && import_template_models() {
                                    model_drafts_from_provider_template(&selected_template_id())
                                } else {
                                    Vec::new()
                                },
                            });
                            provider_modal_open.set(false);
                        },
                        if editing { "Save provider" } else { "Create provider" }
                    }
                }
            }
        }
    }
}

fn effective_template_base_url_id(provider_template_id: &str, selected_id: &str) -> String {
    let Some(template) = provider_template(provider_template_id) else {
        return String::new();
    };
    if template
        .base_urls
        .iter()
        .any(|base_url| base_url.id == selected_id)
    {
        selected_id.to_string()
    } else {
        template
            .base_urls
            .first()
            .map(|base_url| base_url.id.to_string())
            .unwrap_or_default()
    }
}

fn provider_template_base_url_or_input(
    provider_template_id: &str,
    selected_base_url_id: &str,
    input: &str,
) -> String {
    let effective_id = effective_template_base_url_id(provider_template_id, selected_base_url_id);
    provider_base_url_template(provider_template_id, &effective_id)
        .map(|base_url| base_url.base_url.to_string())
        .unwrap_or_else(|| input.to_string())
}

#[cfg(test)]
mod provider_editor_tests {
    use super::*;

    #[test]
    fn template_base_url_selection_falls_back_to_first_api() {
        assert_eq!(
            effective_template_base_url_id("deepseek", "token_plan_cn"),
            "official"
        );
    }

    #[test]
    fn template_base_url_save_uses_effective_api() {
        assert_eq!(
            provider_template_base_url_or_input("deepseek", "token_plan_cn", ""),
            "https://api.deepseek.com"
        );
        assert_eq!(
            provider_template_base_url_or_input("custom", "", "https://example.test/v1"),
            "https://example.test/v1"
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ModelEditorModal(
    mut model_modal_open: Signal<bool>,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_modalities: Signal<ModelModalities>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    on_add_model: EventHandler<ModelDraft>,
) -> Element {
    let editing = !selected_model_id().trim().is_empty();

    rsx! {
        div { class: "settings-nested-modal-backdrop",
            div { class: "settings-nested-modal",
                div { class: "settings-nested-modal-header",
                    div { class: "text-base font-semibold text-[var(--text-strong)]",
                        if editing { "Edit model" } else { "Add model" }
                    }
                    button {
                        class: "settings-icon-button",
                        onclick: move |_| model_modal_open.set(false),
                        "×"
                    }
                }
                div { class: "settings-model-form",
                    input {
                        class: "settings-input",
                        value: "{model_name_input()}",
                        placeholder: "Display name",
                        oninput: move |event| model_name_input.set(event.value()),
                    }
                    input {
                        class: "settings-input",
                        value: "{model_api_model_input()}",
                        placeholder: "API model id",
                        oninput: move |event| model_api_model_input.set(event.value()),
                    }
                    input {
                        class: "settings-input",
                        value: "{model_max_retries_input()}",
                        placeholder: "Max retries",
                        oninput: move |event| model_max_retries_input.set(event.value()),
                    }
                    input {
                        class: "settings-input",
                        value: "{model_max_context_tokens_input()}",
                        placeholder: "Max context tokens",
                        oninput: move |event| model_max_context_tokens_input.set(event.value()),
                    }
                    input {
                        class: "settings-input",
                        value: "{model_max_completion_tokens_input()}",
                        placeholder: "Max completion tokens",
                        oninput: move |event| model_max_completion_tokens_input.set(event.value()),
                    }
                    div { class: "settings-modality-field settings-field-wide",
                        div { class: "settings-modality-title", "Input modalities" }
                        ModalityOptions {
                            model_modalities,
                            input: true,
                        }
                    }
                    div { class: "settings-modality-field settings-field-wide",
                        div { class: "settings-modality-title", "Output modalities" }
                        ModalityOptions {
                            model_modalities,
                            input: false,
                        }
                    }
                    label { class: "settings-checkbox",
                        input {
                            r#type: "checkbox",
                            checked: model_parallel_tool_calls(),
                            onchange: move |event| model_parallel_tool_calls.set(event.checked()),
                        }
                        span { "Parallel tool calls" }
                    }
                    label { class: "settings-checkbox",
                        input {
                            r#type: "checkbox",
                            checked: model_is_default(),
                            onchange: move |event| model_is_default.set(event.checked()),
                        }
                        span { "Default model" }
                    }
                }
                div { class: "settings-nested-modal-footer",
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| model_modal_open.set(false),
                        "Cancel"
                    }
                    button {
                        class: "settings-primary-button",
                        onclick: move |_| {
                            on_add_model.call(ModelDraft {
                                id: (!selected_model_id().trim().is_empty())
                                    .then_some(selected_model_id()),
                                provider_id: Some(model_provider_id()),
                                name: model_name_input(),
                                api_model: model_api_model_input(),
                                modalities: normalize_model_modalities(model_modalities()),
                                is_default: model_is_default(),
                                max_retries: model_max_retries_input(),
                                max_context_tokens: model_max_context_tokens_input(),
                                max_completion_tokens: model_max_completion_tokens_input(),
                                parallel_tool_calls: model_parallel_tool_calls(),
                            });
                            model_modal_open.set(false);
                        },
                        if editing { "Save model" } else { "Create model" }
                    }
                }
            }
        }
    }
}

fn reset_model_form(
    provider_id: &str,
    model_rows: &[ModelRow],
    mut selected_model_id: Signal<String>,
    mut model_name_input: Signal<String>,
    mut model_api_model_input: Signal<String>,
    mut model_modalities: Signal<ModelModalities>,
    mut model_max_retries_input: Signal<String>,
    mut model_max_context_tokens_input: Signal<String>,
    mut model_max_completion_tokens_input: Signal<String>,
    mut model_parallel_tool_calls: Signal<bool>,
    mut model_is_default: Signal<bool>,
) {
    selected_model_id.set(String::new());
    model_name_input.set(String::new());
    model_api_model_input.set(String::new());
    model_modalities.set(ModelModalities::default());
    model_max_retries_input.set("20".to_string());
    model_max_context_tokens_input.set("128000".to_string());
    model_max_completion_tokens_input.set("1024".to_string());
    model_parallel_tool_calls.set(true);
    let provider_has_models = model_rows
        .iter()
        .any(|model| model.provider_id == provider_id);
    model_is_default.set(!provider_has_models);
}

fn model_drafts_from_provider_template(provider_template_id: &str) -> Vec<ModelDraft> {
    provider_template(provider_template_id)
        .map(|template| {
            template
                .models
                .iter()
                .map(|model| ModelDraft {
                    id: None,
                    provider_id: None,
                    name: model.name.to_string(),
                    api_model: model.api_model.to_string(),
                    modalities: normalize_model_modalities(model.modalities()),
                    is_default: false,
                    max_retries: model.max_retries.to_string(),
                    max_context_tokens: model.max_context_tokens.to_string(),
                    max_completion_tokens: model.max_completion_tokens.to_string(),
                    parallel_tool_calls: model.parallel_tool_calls,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[component]
fn ModalityOptions(mut model_modalities: Signal<ModelModalities>, input: bool) -> Element {
    rsx! {
        div { class: "settings-modality-options",
            for modality in MODEL_MODALITY_OPTIONS {
                {
                    let checked = modality_selected(&model_modalities(), input, modality);
                    let disabled = modality == ModelModality::Text;
                    rsx! {
                        label { class: if disabled { "settings-checkbox is-disabled" } else { "settings-checkbox" },
                            input {
                                r#type: "checkbox",
                                checked,
                                disabled,
                                onchange: move |event| {
                                    let mut next = model_modalities();
                                    set_model_modality(&mut next, input, modality, event.checked());
                                    model_modalities.set(normalize_model_modalities(next));
                                },
                            }
                            span { "{modality_label(modality)}" }
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ModelListItem(
    model: ModelRow,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_modalities: Signal<ModelModalities>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    model_modal_open: Signal<bool>,
    on_delete_model: EventHandler<String>,
) -> Element {
    let id = model.id.clone();
    let provider_id = model.provider_id.clone();
    let name = model.name.clone();
    let api_model = model.api_model.clone();
    let modalities = normalize_model_modalities(model.modalities.clone());
    let max_retries = model.max_retries.to_string();
    let max_context_tokens = model.max_context_tokens.to_string();
    let max_completion_tokens = model.max_completion_tokens.to_string();
    let parallel_tool_calls = model.parallel_tool_calls.unwrap_or(true);
    let is_default = model.is_default;

    rsx! {
        div { class: "settings-model-row",
            div { class: "settings-model-row-main",
                div { class: "min-w-0 flex-1",
                    div { class: "flex min-w-0 items-center gap-2",
                        div { class: "truncate text-sm font-medium text-[var(--text-strong)]", "{model.name}" }
                        if model.is_default {
                            span { class: "settings-model-default-badge", "Default" }
                        }
                    }
                    div { class: "truncate settings-muted-text", "{model.api_model}" }
                }
            }
            div { class: "settings-item-actions",
                button {
                    class: "settings-item-action-button",
                    onclick: move |_| {
                        selected_model_id.set(id.clone());
                        model_provider_id.set(provider_id.clone());
                        model_name_input.set(name.clone());
                        model_api_model_input.set(api_model.clone());
                        model_modalities.set(modalities.clone());
                        model_max_retries_input.set(max_retries.clone());
                        model_max_context_tokens_input.set(max_context_tokens.clone());
                        model_max_completion_tokens_input.set(max_completion_tokens.clone());
                        model_parallel_tool_calls.set(parallel_tool_calls);
                        model_is_default.set(is_default);
                        model_modal_open.set(true);
                    },
                    "Edit"
                }
                button {
                    class: "settings-item-action-button is-danger",
                    onclick: {
                        let id = model.id.clone();
                        move |_| on_delete_model.call(id.clone())
                    },
                    "Delete"
                }
            }
        }
    }
}

const MODEL_MODALITY_OPTIONS: [ModelModality; 4] = [
    ModelModality::Text,
    ModelModality::Image,
    ModelModality::Audio,
    ModelModality::Video,
];

fn modality_label(modality: ModelModality) -> &'static str {
    match modality {
        ModelModality::Text => "Text",
        ModelModality::Image => "Image",
        ModelModality::Audio => "Audio",
        ModelModality::Video => "Video",
    }
}

fn modality_selected(modalities: &ModelModalities, input: bool, modality: ModelModality) -> bool {
    if input {
        modalities.input.contains(&modality)
    } else {
        modalities.output.contains(&modality)
    }
}

fn set_model_modality(
    modalities: &mut ModelModalities,
    input: bool,
    modality: ModelModality,
    selected: bool,
) {
    let values = if input {
        &mut modalities.input
    } else {
        &mut modalities.output
    };
    if selected {
        if !values.contains(&modality) {
            values.push(modality);
        }
    } else {
        values.retain(|item| *item != modality);
    }
}

fn normalize_model_modalities(mut modalities: ModelModalities) -> ModelModalities {
    dedupe_modalities(&mut modalities.input);
    dedupe_modalities(&mut modalities.output);
    if !modalities.input.contains(&ModelModality::Text) {
        modalities.input.insert(0, ModelModality::Text);
    }
    if !modalities.output.contains(&ModelModality::Text) {
        modalities.output.insert(0, ModelModality::Text);
    }
    modalities
}

fn dedupe_modalities(modalities: &mut Vec<ModelModality>) {
    let mut deduped = Vec::new();
    for modality in modalities.drain(..) {
        if !deduped.contains(&modality) {
            deduped.push(modality);
        }
    }
    *modalities = deduped;
}

#[allow(clippy::too_many_arguments)]
fn reset_mcp_form(
    mut selected_mcp_server_id: Signal<String>,
    mut mcp_name_input: Signal<String>,
    mut mcp_enabled_input: Signal<bool>,
    mut mcp_transport_input: Signal<String>,
    mut mcp_command_input: Signal<String>,
    mut mcp_args_input: Signal<String>,
    mut mcp_cwd_input: Signal<String>,
    mut mcp_env_json_input: Signal<String>,
    mut mcp_url_input: Signal<String>,
    mut mcp_headers_json_input: Signal<String>,
    mut mcp_auth_input: Signal<String>,
    mut mcp_timeout_ms_input: Signal<String>,
    mut mcp_connect_timeout_ms_input: Signal<String>,
    mut mcp_tools_include_input: Signal<String>,
    mut mcp_tools_exclude_input: Signal<String>,
) {
    selected_mcp_server_id.set(String::new());
    mcp_name_input.set(String::new());
    mcp_enabled_input.set(true);
    mcp_transport_input.set("stdio".to_string());
    mcp_command_input.set(String::new());
    mcp_args_input.set(String::new());
    mcp_cwd_input.set("${workspace}".to_string());
    mcp_env_json_input.set("{}".to_string());
    mcp_url_input.set(String::new());
    mcp_headers_json_input.set("{}".to_string());
    mcp_auth_input.set(String::new());
    mcp_timeout_ms_input.set("120000".to_string());
    mcp_connect_timeout_ms_input.set("10000".to_string());
    mcp_tools_include_input.set(String::new());
    mcp_tools_exclude_input.set(String::new());
}

#[allow(clippy::too_many_arguments)]
fn set_mcp_form_from_row(
    server: &McpServerRow,
    mut selected_mcp_server_id: Signal<String>,
    mut mcp_name_input: Signal<String>,
    mut mcp_enabled_input: Signal<bool>,
    mut mcp_transport_input: Signal<String>,
    mut mcp_command_input: Signal<String>,
    mut mcp_args_input: Signal<String>,
    mut mcp_cwd_input: Signal<String>,
    mut mcp_env_json_input: Signal<String>,
    mut mcp_url_input: Signal<String>,
    mut mcp_headers_json_input: Signal<String>,
    mut mcp_auth_input: Signal<String>,
    mut mcp_timeout_ms_input: Signal<String>,
    mut mcp_connect_timeout_ms_input: Signal<String>,
    mut mcp_tools_include_input: Signal<String>,
    mut mcp_tools_exclude_input: Signal<String>,
) {
    selected_mcp_server_id.set(server.id.clone());
    mcp_name_input.set(server.name.clone());
    mcp_enabled_input.set(server.enabled);
    mcp_transport_input.set(server.transport.clone());
    mcp_command_input.set(server.command.clone());
    mcp_args_input.set(server.args.clone());
    mcp_cwd_input.set(server.cwd.clone());
    mcp_env_json_input.set(server.env_json.clone());
    mcp_url_input.set(server.url.clone());
    mcp_headers_json_input.set(server.headers_json.clone());
    mcp_auth_input.set(server.auth.clone());
    mcp_timeout_ms_input.set(server.timeout_ms.clone());
    mcp_connect_timeout_ms_input.set(server.connect_timeout_ms.clone());
    mcp_tools_include_input.set(server.tools_include.clone());
    mcp_tools_exclude_input.set(server.tools_exclude.clone());
}

fn mcp_server_detail(server: &McpServerRow) -> String {
    match normalized_mcp_transport(&server.transport).as_str() {
        "stdio" => {
            let args = server.args.replace('\n', " ");
            format!("{} {}", server.command, args).trim().to_string()
        }
        _ => server.url.clone(),
    }
}

fn normalized_mcp_transport(value: &str) -> String {
    match value.trim() {
        "http" | "streamable-http" | "streamable_http" => "streamable_http".to_string(),
        "sse" => "sse".to_string(),
        _ => "stdio".to_string(),
    }
}

fn config_toggle_mcp_server(config: &str, name: &str, active: bool) -> String {
    let name = name.trim();
    if name.is_empty() {
        return config.to_string();
    }
    let mut servers = config_list(config, &["mcp", "servers"]);
    servers.retain(|server| server.trim() != name);
    if active {
        servers.push(name.to_string());
    }
    config_set_list(config, &["mcp", "servers"], servers)
}

#[allow(clippy::too_many_arguments)]
#[component]
fn McpSettings(
    config_yaml_input: Signal<String>,
    mcp_server_rows: Signal<Vec<McpServerRow>>,
    selected_mcp_server_id: Signal<String>,
    mcp_name_input: Signal<String>,
    mcp_enabled_input: Signal<bool>,
    mcp_transport_input: Signal<String>,
    mcp_command_input: Signal<String>,
    mcp_args_input: Signal<String>,
    mcp_cwd_input: Signal<String>,
    mcp_env_json_input: Signal<String>,
    mcp_url_input: Signal<String>,
    mcp_headers_json_input: Signal<String>,
    mcp_auth_input: Signal<String>,
    mcp_timeout_ms_input: Signal<String>,
    mcp_connect_timeout_ms_input: Signal<String>,
    mcp_tools_include_input: Signal<String>,
    mcp_tools_exclude_input: Signal<String>,
    on_refresh_mcp_servers: EventHandler<()>,
    on_save_mcp_server: EventHandler<McpServerDraft>,
    on_delete_mcp_server: EventHandler<String>,
) -> Element {
    let mut mcp_modal_open = use_signal(|| false);
    let active_servers = config_list(&config_yaml_input(), &["mcp", "servers"]);

    rsx! {
        div { class: "mt-5 space-y-4",
            div { class: "flex items-center justify-between gap-3",
                label { class: "settings-field-label", "MCP servers" }
                div { class: "flex items-center gap-2",
                    button {
                        class: "settings-outline-button px-3 py-1.5 text-xs",
                        onclick: move |_| on_refresh_mcp_servers.call(()),
                        "Refresh"
                    }
                    button {
                        class: "settings-outline-button px-3 py-1.5 text-xs",
                        onclick: move |_| {
                            reset_mcp_form(
                                selected_mcp_server_id,
                                mcp_name_input,
                                mcp_enabled_input,
                                mcp_transport_input,
                                mcp_command_input,
                                mcp_args_input,
                                mcp_cwd_input,
                                mcp_env_json_input,
                                mcp_url_input,
                                mcp_headers_json_input,
                                mcp_auth_input,
                                mcp_timeout_ms_input,
                                mcp_connect_timeout_ms_input,
                                mcp_tools_include_input,
                                mcp_tools_exclude_input,
                            );
                            mcp_modal_open.set(true);
                        },
                        "Add server"
                    }
                }
            }

            div { class: "settings-provider-accordion-list",
                if mcp_server_rows().is_empty() {
                    div { class: "settings-provider-empty", "No MCP servers yet. Add one to expose external tools." }
                }
                for server in mcp_server_rows().iter().cloned() {
                    McpServerListItem {
                        server,
                        active_servers: active_servers.clone(),
                        config_yaml_input,
                        selected_mcp_server_id,
                        mcp_name_input,
                        mcp_enabled_input,
                        mcp_transport_input,
                        mcp_command_input,
                        mcp_args_input,
                        mcp_cwd_input,
                        mcp_env_json_input,
                        mcp_url_input,
                        mcp_headers_json_input,
                        mcp_auth_input,
                        mcp_timeout_ms_input,
                        mcp_connect_timeout_ms_input,
                        mcp_tools_include_input,
                        mcp_tools_exclude_input,
                        mcp_modal_open,
                        on_delete_mcp_server,
                    }
                }
            }

            div { class: "settings-muted-text", "Active MCP servers are stored in config.yaml as mcp.servers. Command, args, cwd, URL, headers, env, and auth support template variables such as ${{workspace}}. Use Restart session runtime after saving to reload tools." }

            if mcp_modal_open() {
                McpServerEditorModal {
                    mcp_modal_open,
                    selected_mcp_server_id,
                    mcp_name_input,
                    mcp_enabled_input,
                    mcp_transport_input,
                    mcp_command_input,
                    mcp_args_input,
                    mcp_cwd_input,
                    mcp_env_json_input,
                    mcp_url_input,
                    mcp_headers_json_input,
                    mcp_auth_input,
                    mcp_timeout_ms_input,
                    mcp_connect_timeout_ms_input,
                    mcp_tools_include_input,
                    mcp_tools_exclude_input,
                    on_save_mcp_server,
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn McpServerListItem(
    server: McpServerRow,
    active_servers: Vec<String>,
    config_yaml_input: Signal<String>,
    selected_mcp_server_id: Signal<String>,
    mcp_name_input: Signal<String>,
    mcp_enabled_input: Signal<bool>,
    mcp_transport_input: Signal<String>,
    mcp_command_input: Signal<String>,
    mcp_args_input: Signal<String>,
    mcp_cwd_input: Signal<String>,
    mcp_env_json_input: Signal<String>,
    mcp_url_input: Signal<String>,
    mcp_headers_json_input: Signal<String>,
    mcp_auth_input: Signal<String>,
    mcp_timeout_ms_input: Signal<String>,
    mcp_connect_timeout_ms_input: Signal<String>,
    mcp_tools_include_input: Signal<String>,
    mcp_tools_exclude_input: Signal<String>,
    mcp_modal_open: Signal<bool>,
    on_delete_mcp_server: EventHandler<String>,
) -> Element {
    let active = active_servers.iter().any(|name| name == &server.name);
    let id = server.id.clone();
    let details = mcp_server_detail(&server);

    rsx! {
        div { class: "settings-model-row",
            div { class: "settings-model-row-main",
                label { class: "settings-checkbox",
                    input {
                        r#type: "checkbox",
                        checked: active,
                        onchange: {
                            let name = server.name.clone();
                            move |event| {
                                config_yaml_input.set(config_toggle_mcp_server(
                                    &config_yaml_input(),
                                    &name,
                                    event.checked(),
                                ));
                            }
                        },
                    }
                    span { "Active" }
                }
                div { class: "min-w-0 flex-1",
                    div { class: "flex min-w-0 items-center gap-2",
                        div { class: "truncate text-sm font-medium text-[var(--text-strong)]", "{server.name}" }
                        span { class: "settings-model-default-badge", "{server.transport}" }
                        if !server.enabled {
                            span { class: "settings-model-default-badge", "Disabled" }
                        }
                    }
                    div { class: "truncate settings-muted-text", "{details}" }
                }
            }
            div { class: "settings-item-actions",
                button {
                    class: "settings-item-action-button",
                    onclick: {
                        let server = server.clone();
                        move |_| {
                            set_mcp_form_from_row(
                                &server,
                                selected_mcp_server_id,
                                mcp_name_input,
                                mcp_enabled_input,
                                mcp_transport_input,
                                mcp_command_input,
                                mcp_args_input,
                                mcp_cwd_input,
                                mcp_env_json_input,
                                mcp_url_input,
                                mcp_headers_json_input,
                                mcp_auth_input,
                                mcp_timeout_ms_input,
                                mcp_connect_timeout_ms_input,
                                mcp_tools_include_input,
                                mcp_tools_exclude_input,
                            );
                            mcp_modal_open.set(true);
                        }
                    },
                    "Edit"
                }
                button {
                    class: "settings-item-action-button is-danger",
                    onclick: move |_| {
                        config_yaml_input.set(config_toggle_mcp_server(
                            &config_yaml_input(),
                            &server.name,
                            false,
                        ));
                        on_delete_mcp_server.call(id.clone());
                    },
                    "Delete"
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn McpServerEditorModal(
    mut mcp_modal_open: Signal<bool>,
    selected_mcp_server_id: Signal<String>,
    mcp_name_input: Signal<String>,
    mcp_enabled_input: Signal<bool>,
    mcp_transport_input: Signal<String>,
    mcp_command_input: Signal<String>,
    mcp_args_input: Signal<String>,
    mcp_cwd_input: Signal<String>,
    mcp_env_json_input: Signal<String>,
    mcp_url_input: Signal<String>,
    mcp_headers_json_input: Signal<String>,
    mcp_auth_input: Signal<String>,
    mcp_timeout_ms_input: Signal<String>,
    mcp_connect_timeout_ms_input: Signal<String>,
    mcp_tools_include_input: Signal<String>,
    mcp_tools_exclude_input: Signal<String>,
    on_save_mcp_server: EventHandler<McpServerDraft>,
) -> Element {
    let editing = !selected_mcp_server_id().trim().is_empty();
    let transport = normalized_mcp_transport(&mcp_transport_input());
    let previous_name = use_signal(|| mcp_name_input());

    rsx! {
        div { class: "settings-nested-modal-backdrop",
            div { class: "settings-nested-modal",
                div { class: "settings-nested-modal-header",
                    div { class: "text-base font-semibold text-[var(--text-strong)]",
                        if editing { "Edit MCP server" } else { "Add MCP server" }
                    }
                    button {
                        class: "settings-icon-button",
                        onclick: move |_| mcp_modal_open.set(false),
                        "×"
                    }
                }
                div { class: "settings-model-form",
                    label { class: "settings-field",
                        span { "Name" }
                        input {
                            class: "settings-input",
                            value: "{mcp_name_input()}",
                            placeholder: "filesystem",
                            oninput: move |event| mcp_name_input.set(event.value()),
                        }
                    }
                    label { class: "settings-field",
                        span { "Transport" }
                        select {
                            class: "settings-input",
                            value: "{transport}",
                            onchange: move |event| mcp_transport_input.set(event.value()),
                            option { value: "stdio", "stdio" }
                            option { value: "streamable_http", "streamable_http" }
                            option { value: "sse", "sse" }
                        }
                    }
                    label { class: "settings-checkbox",
                        input {
                            r#type: "checkbox",
                            checked: mcp_enabled_input(),
                            onchange: move |event| mcp_enabled_input.set(event.checked()),
                        }
                        span { "Enabled" }
                    }
                    if transport == "stdio" {
                        label { class: "settings-field settings-field-wide",
                            span { "Command" }
                            input {
                                class: "settings-input",
                                value: "{mcp_command_input()}",
                                placeholder: "npx",
                                oninput: move |event| mcp_command_input.set(event.value()),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Arguments" }
                            textarea {
                                class: "settings-small-textarea",
                                value: "{mcp_args_input()}",
                                placeholder: "One argument per line",
                                oninput: move |event| mcp_args_input.set(event.value()),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Working directory" }
                            input {
                                class: "settings-input",
                                value: "{mcp_cwd_input()}",
                                placeholder: "${{workspace}}",
                                oninput: move |event| mcp_cwd_input.set(event.value()),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Environment JSON" }
                            textarea {
                                class: "settings-small-textarea",
                                value: "{mcp_env_json_input()}",
                                placeholder: "{{\"MCP_LOG_LEVEL\":\"info\"}}",
                                oninput: move |event| mcp_env_json_input.set(event.value()),
                            }
                        }
                    } else {
                        label { class: "settings-field settings-field-wide",
                            span { "URL" }
                            input {
                                class: "settings-input",
                                value: "{mcp_url_input()}",
                                placeholder: "http://localhost:8000/mcp",
                                oninput: move |event| mcp_url_input.set(event.value()),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Headers JSON" }
                            textarea {
                                class: "settings-small-textarea",
                                value: "{mcp_headers_json_input()}",
                                placeholder: "{{\"X-API-Key\":\"...\"}}",
                                oninput: move |event| mcp_headers_json_input.set(event.value()),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Bearer token" }
                            input {
                                class: "settings-input",
                                value: "{mcp_auth_input()}",
                                placeholder: "Optional",
                                oninput: move |event| mcp_auth_input.set(event.value()),
                            }
                        }
                    }
                    label { class: "settings-field",
                        span { "Call timeout ms" }
                        input {
                            class: "settings-input",
                            value: "{mcp_timeout_ms_input()}",
                            placeholder: "120000",
                            oninput: move |event| mcp_timeout_ms_input.set(event.value()),
                        }
                    }
                    label { class: "settings-field",
                        span { "Connect timeout ms" }
                        input {
                            class: "settings-input",
                            value: "{mcp_connect_timeout_ms_input()}",
                            placeholder: "10000",
                            oninput: move |event| mcp_connect_timeout_ms_input.set(event.value()),
                        }
                    }
                    label { class: "settings-field settings-field-wide",
                        span { "Include tools" }
                        textarea {
                            class: "settings-small-textarea",
                            value: "{mcp_tools_include_input()}",
                            placeholder: "One tool name per line. Empty means all.",
                            oninput: move |event| mcp_tools_include_input.set(event.value()),
                        }
                    }
                    label { class: "settings-field settings-field-wide",
                        span { "Exclude tools" }
                        textarea {
                            class: "settings-small-textarea",
                            value: "{mcp_tools_exclude_input()}",
                            placeholder: "One tool name per line",
                            oninput: move |event| mcp_tools_exclude_input.set(event.value()),
                        }
                    }
                }
                div { class: "settings-nested-modal-footer",
                    button {
                        class: "settings-outline-button",
                        onclick: move |_| mcp_modal_open.set(false),
                        "Cancel"
                    }
                    button {
                        class: "settings-primary-button",
                        onclick: move |_| {
                            on_save_mcp_server.call(McpServerDraft {
                                id: (!selected_mcp_server_id().trim().is_empty())
                                    .then_some(selected_mcp_server_id()),
                                previous_name: previous_name(),
                                name: mcp_name_input(),
                                enabled: mcp_enabled_input(),
                                transport: mcp_transport_input(),
                                command: mcp_command_input(),
                                args: mcp_args_input(),
                                cwd: mcp_cwd_input(),
                                env_json: mcp_env_json_input(),
                                url: mcp_url_input(),
                                headers_json: mcp_headers_json_input(),
                                auth: mcp_auth_input(),
                                timeout_ms: mcp_timeout_ms_input(),
                                connect_timeout_ms: mcp_connect_timeout_ms_input(),
                                tools_include: mcp_tools_include_input(),
                                tools_exclude: mcp_tools_exclude_input(),
                            });
                            mcp_modal_open.set(false);
                        },
                        if editing { "Save server" } else { "Create server" }
                    }
                }
            }
        }
    }
}

#[component]
fn ConfigSettings(config_yaml_input: Signal<String>, model_rows: Signal<Vec<ModelRow>>) -> Element {
    rsx! {
        div { class: "mt-5 space-y-2",
            ConfigSection { title: "agent",
                div { class: "settings-config-grid",
                    label { class: "settings-field settings-field-wide",
                        span { "Model" }
                        ModelSelect {
                            config_yaml_input,
                            model_rows,
                            path: &["agent", "model"],
                        }
                    }
                    div { class: "settings-field settings-field-wide",
                        span { "Extra rules" }
                        StringListEditor {
                            config_yaml_input,
                            path: &["agent", "rules"],
                            add_label: "Add rule",
                        }
                    }
                }
            }
            ConfigSection { title: "mcp",
                div { class: "settings-config-grid",
                    div { class: "settings-field settings-field-wide",
                        span { "Active servers" }
                        StringListEditor {
                            config_yaml_input,
                            path: &["mcp", "servers"],
                            add_label: "Add server",
                        }
                    }
                }
            }
            ConfigSection { title: "tools",
                div { class: "settings-config-grid",
                    div { class: "settings-field settings-field-wide",
                        span { "Manifests" }
                        StringListEditor {
                            config_yaml_input,
                            path: &["tools", "manifests"],
                            add_label: "Add manifest",
                        }
                    }
                    label { class: "settings-field",
                        span { "Command timeout max ms" }
                        input {
                            class: "settings-input",
                            value: "{config_string(&config_yaml_input(), &[\"tools\", \"command_timeout_max_ms\"])}",
                            oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["tools", "command_timeout_max_ms"], &event.value())),
                        }
                    }
                }
            }
            details { class: "settings-yaml-preview",
                summary { "config.yaml preview" }
                textarea {
                    class: "settings-config-textarea",
                    value: "{config_yaml_input()}",
                    spellcheck: "false",
                    readonly: true,
                }
            }
            div { class: "settings-muted-text", "Saved to Data home/config.yaml. Use the fields above to edit this file." }
        }
    }
}

#[component]
fn ConfigSection(title: &'static str, children: Element) -> Element {
    rsx! {
        section { class: "settings-config-section",
            div { class: "settings-section-title", "{title}" }
            div { class: "settings-config-section-body", {children} }
        }
    }
}

#[component]
fn StringListEditor(
    config_yaml_input: Signal<String>,
    path: &'static [&'static str],
    add_label: &'static str,
) -> Element {
    let items = config_list(&config_yaml_input(), path);
    rsx! {
        div { class: "settings-list-editor",
            if items.is_empty() {
                div { class: "settings-list-empty", "No items" }
            }
            for (index, value) in items.iter().enumerate() {
                div { class: "settings-list-row",
                    input {
                        class: "settings-input",
                        value: "{value}",
                        oninput: move |event| config_yaml_input.set(config_update_list_item(&config_yaml_input(), path, index, &event.value())),
                    }
                    button {
                        class: "settings-list-delete-button",
                        title: "Remove item",
                        onclick: move |_| config_yaml_input.set(config_remove_list_item(&config_yaml_input(), path, index)),
                        "×"
                    }
                }
            }
            button {
                class: "settings-list-add-button",
                onclick: move |_| config_yaml_input.set(config_add_list_item(&config_yaml_input(), path)),
                "{add_label}"
            }
        }
    }
}
#[component]
fn ModelSelect(
    config_yaml_input: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    path: &'static [&'static str],
) -> Element {
    let selected = config_model_id(&config_yaml_input(), path);
    rsx! {
        select {
            class: "settings-input",
            value: "{selected}",
            oninput: move |event| {
                let value = event.value();
                if value.trim().is_empty() {
                    config_yaml_input.set(config_with_no_model(&config_yaml_input(), path));
                } else {
                    config_yaml_input.set(config_with_model_id(&config_yaml_input(), path, &value));
                }
            },
            option { value: "", selected: selected.is_empty(), "None (use database default)" }
            for model in model_rows().iter() {
                option {
                    value: "{model.id}",
                    selected: selected == model.id,
                    if model.is_default {
                        "{model.name} · {model.api_model} · default"
                    } else {
                        "{model.name} · {model.api_model}"
                    }
                }
            }
        }
    }
}

fn choose_directory(current_value: String) -> Option<String> {
    let mut dialog = FileDialog::new();
    let current = current_value.trim();
    if !current.is_empty() {
        let current = desktop_config_path_to_absolute(current).unwrap_or_else(|_| current.into());
        dialog = dialog.set_directory(current);
    }
    dialog
        .pick_folder()
        .map(|path| desktop_path_to_config_string(&path))
}
