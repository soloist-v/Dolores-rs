use crate::config_editor::{
    config_add_list_item, config_list, config_model_id, config_remove_list_item,
    config_set_number_text, config_set_string, config_string, config_update_list_item,
    config_with_model_id, config_with_no_model,
};
use dioxus::prelude::*;
use rfd::FileDialog;

#[derive(Clone)]
pub struct SettingsSaveRequest {
    pub data_home: String,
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
}

#[derive(Clone, PartialEq)]
pub struct ModelRow {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub api_model: String,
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
    pub is_default: bool,
    pub max_retries: String,
    pub max_context_tokens: String,
    pub max_completion_tokens: String,
    pub parallel_tool_calls: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPanelKind {
    DataStorage,
    Models,
    Config,
}

impl SettingsPanelKind {
    fn title(self) -> &'static str {
        match self {
            Self::DataStorage => "Desktop data storage",
            Self::Models => "Models",
            Self::Config => "Config",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::DataStorage => "Choose where Dolores stores sessions and desktop data.",
            Self::Models => "Manage providers and the models under each provider.",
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
                    on_select.call(SettingsPanelKind::DataStorage);
                    on_close.call(());
                },
                span { "Desktop data storage" }
                small { "Data home path" }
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
                    on_select.call(SettingsPanelKind::Config);
                    on_close.call(());
                },
                span { "Config" }
                small { "Agent, tools, rebuilder" }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
pub fn SettingsPanel(
    kind: SettingsPanelKind,
    data_home_input: Signal<String>,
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
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    current_data_home: String,
    on_close: EventHandler<()>,
    on_refresh_providers: EventHandler<()>,
    on_refresh_models: EventHandler<()>,
    on_add_provider: EventHandler<ProviderDraft>,
    on_add_model: EventHandler<ModelDraft>,
    on_delete_model: EventHandler<String>,
    on_save: EventHandler<SettingsSaveRequest>,
) -> Element {
    rsx! {
        div { class: "fixed inset-0 z-50 flex items-center justify-center bg-black/30 px-4",
            div { class: "settings-dialog w-full rounded-lg border border-stone-200 bg-white p-5 shadow-xl",
                div { class: "flex items-start justify-between gap-4",
                    div {
                        div { class: "text-lg font-semibold tracking-tight", "{kind.title()}" }
                        div { class: "mt-1 text-sm text-stone-500", "{kind.subtitle()}" }
                    }
                    button {
                        class: "inline-flex h-8 w-8 items-center justify-center rounded-md text-stone-500 transition hover:bg-stone-100",
                        onclick: move |_| on_close.call(()),
                        "×"
                    }
                }

                match kind {
                    SettingsPanelKind::DataStorage => rsx! {
                        DataStorageSettings {
                            data_home_input,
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
                        class: "rounded-md border border-stone-300 bg-white px-4 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                        onclick: move |_| on_close.call(()),
                        "Cancel"
                    }
                    button {
                        class: "rounded-md bg-blue-600 px-4 py-2 text-sm font-semibold text-white shadow-sm transition hover:bg-blue-700",
                        onclick: move |_| {
                            on_save.call(SettingsSaveRequest {
                                data_home: data_home_input(),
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
fn DataStorageSettings(data_home_input: Signal<String>, current_data_home: String) -> Element {
    rsx! {
        div { class: "mt-5 space-y-2",
            label { class: "block text-sm font-medium text-slate-700", "Data home" }
            div { class: "grid grid-cols-settings gap-2",
                input {
                    class: "w-full rounded-md border border-stone-300 bg-white px-3 py-2 text-sm text-slate-900 outline-none transition focus:border-blue-500 focus:ring-2 focus:ring-blue-100",
                    value: "{data_home_input()}",
                    oninput: move |event| data_home_input.set(event.value()),
                }
                button {
                    class: "rounded-md border border-stone-300 bg-white px-4 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                    onclick: move |_| {
                        if let Some(path) = choose_directory(data_home_input()) {
                            data_home_input.set(path);
                        }
                    },
                    "Browse"
                }
            }
            div { class: "text-xs text-stone-500", "Current: {current_data_home}" }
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
) -> Element {
    let creating_provider = move || expanded_provider_id() == NEW_PROVIDER_ID;

    rsx! {
        div { class: "mt-5 space-y-4",
            div { class: "flex items-center justify-between gap-3",
                label { class: "block text-sm font-medium text-slate-700", "Providers" }
                div { class: "flex items-center gap-2",
                    button {
                        class: "rounded-md border border-stone-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-stone-100",
                        onclick: move |_| {
                            on_refresh_providers.call(());
                            on_refresh_models.call(());
                        },
                        "Refresh"
                    }
                    button {
                        class: "rounded-md border border-stone-300 bg-white px-3 py-1.5 text-xs font-medium text-slate-700 transition hover:bg-stone-100",
                        onclick: move |_| {
                            expanded_provider_id.set(NEW_PROVIDER_ID.to_string());
                            selected_provider_id.set(String::new());
                            provider_name_input.set(String::new());
                            provider_base_url_input.set(String::new());
                            provider_key_input.set(String::new());
                            selected_model_id.set(String::new());
                            model_provider_id.set(String::new());
                        },
                        "Add provider"
                    }
                }
            }

            if creating_provider() {
                ProviderEditorPanel {
                    title: "New provider",
                    is_new: true,
                    provider_id: None,
                    provider_name_input,
                    provider_base_url_input,
                    provider_key_input,
                    model_rows,
                    selected_model_id,
                    model_provider_id,
                    model_name_input,
                    model_api_model_input,
                    model_max_retries_input,
                    model_max_context_tokens_input,
                    model_max_completion_tokens_input,
                    model_parallel_tool_calls,
                    model_is_default,
                    on_add_provider,
                    on_add_model,
                    on_delete_model,
                    on_cancel: move |_| expanded_provider_id.set(String::new()),
                }
            }

            div { class: "settings-provider-accordion-list",
                if provider_rows().is_empty() && !creating_provider() {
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
                        model_max_retries_input,
                        model_max_context_tokens_input,
                        model_max_completion_tokens_input,
                        model_parallel_tool_calls,
                        model_is_default,
                        on_add_provider,
                        on_add_model,
                        on_delete_model,
                    }
                }
            }
        }
    }
}

const NEW_PROVIDER_ID: &str = "__new_provider__";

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
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    on_add_provider: EventHandler<ProviderDraft>,
    on_add_model: EventHandler<ModelDraft>,
    on_delete_model: EventHandler<String>,
) -> Element {
    let provider_id = provider.id.clone();
    let provider_name = provider.name.clone();
    let provider_base_url = provider.base_url.clone();
    let expanded = expanded_provider_id() == provider_id;
    let model_count = model_rows()
        .iter()
        .filter(|model| model.provider_id == provider_id)
        .count();

    rsx! {
        div { class: if expanded { "settings-provider-accordion is-expanded" } else { "settings-provider-accordion" },
            button {
                class: "settings-provider-header",
                onclick: move |_| {
                    if expanded {
                        expanded_provider_id.set(String::new());
                        return;
                    }
                    expanded_provider_id.set(provider_id.clone());
                    selected_provider_id.set(provider_id.clone());
                    model_provider_id.set(provider_id.clone());
                    provider_name_input.set(provider_name.clone());
                    provider_base_url_input.set(provider_base_url.clone());
                    provider_key_input.set(provider.key.clone());
                    selected_model_id.set(String::new());
                    reset_model_form(
                        &provider_id,
                        &model_rows(),
                        selected_model_id,
                        model_name_input,
                        model_api_model_input,
                        model_max_retries_input,
                        model_max_context_tokens_input,
                        model_max_completion_tokens_input,
                        model_parallel_tool_calls,
                        model_is_default,
                    );
                },
                span { class: "settings-provider-chevron", if expanded { "▾" } else { "▸" } }
                div { class: "min-w-0 flex-1 text-left",
                    div { class: "truncate text-sm font-medium text-slate-800", "{provider.name}" }
                    div { class: "truncate text-xs text-stone-500", "{provider.base_url}" }
                }
                span { class: "settings-provider-count", "{model_count} models" }
            }
            if expanded {
                ProviderEditorPanel {
                    title: "Provider settings",
                    is_new: false,
                    provider_id: Some(provider_id.clone()),
                    provider_name_input,
                    provider_base_url_input,
                    provider_key_input,
                    model_rows,
                    selected_model_id,
                    model_provider_id,
                    model_name_input,
                    model_api_model_input,
                    model_max_retries_input,
                    model_max_context_tokens_input,
                    model_max_completion_tokens_input,
                    model_parallel_tool_calls,
                    model_is_default,
                    on_add_provider,
                    on_add_model,
                    on_delete_model,
                    on_cancel: move |_| expanded_provider_id.set(String::new()),
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ProviderEditorPanel(
    title: &'static str,
    is_new: bool,
    provider_id: Option<String>,
    provider_name_input: Signal<String>,
    provider_base_url_input: Signal<String>,
    provider_key_input: Signal<String>,
    model_rows: Signal<Vec<ModelRow>>,
    selected_model_id: Signal<String>,
    model_provider_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    on_add_provider: EventHandler<ProviderDraft>,
    on_add_model: EventHandler<ModelDraft>,
    on_delete_model: EventHandler<String>,
    on_cancel: EventHandler<()>,
) -> Element {
    let scoped_provider_id = provider_id.clone().unwrap_or_default();
    let provider_models = model_rows()
        .iter()
        .filter(|model| {
            provider_id
                .as_ref()
                .is_none_or(|id| model.provider_id == *id)
        })
        .cloned()
        .collect::<Vec<_>>();
    let editing_model_for_provider = selected_model_id().trim().is_empty()
        || provider_models
            .iter()
            .any(|model| model.id == selected_model_id());
    let show_model_section = provider_id.is_some();

    rsx! {
        div { class: "settings-provider-panel",
            div { class: "settings-provider-panel-title", "{title}" }
            div { class: "settings-model-form",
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
            div { class: "flex justify-end gap-2",
                if is_new {
                    button {
                        class: "rounded-md border border-stone-300 bg-white px-3 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                        onclick: move |_| on_cancel.call(()),
                        "Cancel"
                    }
                }
                button {
                    class: "rounded-md border border-stone-300 bg-white px-3 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                    onclick: move |_| {
                        on_add_provider.call(ProviderDraft {
                            id: provider_id.clone(),
                            name: provider_name_input(),
                            base_url: provider_base_url_input(),
                            key: provider_key_input(),
                        });
                    },
                    if is_new { "Create provider" } else { "Save provider" }
                }
            }

            if show_model_section {
                div { class: "settings-section-title", "Models" }
                div { class: "settings-model-list",
                    if provider_models.is_empty() {
                        div { class: "text-sm text-stone-500", "No models for this provider yet." }
                    }
                    for model in provider_models.iter().cloned() {
                        ModelListItem {
                            model,
                            selected_model_id,
                            model_name_input,
                            model_api_model_input,
                            model_max_retries_input,
                            model_max_context_tokens_input,
                            model_max_completion_tokens_input,
                            model_parallel_tool_calls,
                            model_is_default,
                            on_delete_model,
                        }
                    }
                }
                if editing_model_for_provider {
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
                    div { class: "flex justify-end gap-2",
                        button {
                            class: "rounded-md border border-stone-300 bg-white px-3 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                            onclick: {
                                let scoped_provider_id = scoped_provider_id.clone();
                                move |_| {
                                    selected_model_id.set(String::new());
                                    model_provider_id.set(scoped_provider_id.clone());
                                    reset_model_form(
                                        &scoped_provider_id,
                                        &model_rows(),
                                        selected_model_id,
                                        model_name_input,
                                        model_api_model_input,
                                        model_max_retries_input,
                                        model_max_context_tokens_input,
                                        model_max_completion_tokens_input,
                                        model_parallel_tool_calls,
                                        model_is_default,
                                    );
                                }
                            },
                            "New model"
                        }
                        button {
                            class: "rounded-md border border-stone-300 bg-white px-3 py-2 text-sm font-medium text-slate-700 transition hover:bg-stone-100",
                            onclick: move |_| {
                                on_add_model.call(ModelDraft {
                                    id: (!selected_model_id().trim().is_empty())
                                        .then_some(selected_model_id()),
                                    provider_id: Some(scoped_provider_id.clone()),
                                    name: model_name_input(),
                                    api_model: model_api_model_input(),
                                    is_default: model_is_default(),
                                    max_retries: model_max_retries_input(),
                                    max_context_tokens: model_max_context_tokens_input(),
                                    max_completion_tokens: model_max_completion_tokens_input(),
                                    parallel_tool_calls: model_parallel_tool_calls(),
                                });
                            },
                            if selected_model_id().trim().is_empty() {
                                "Add model"
                            } else {
                                "Save model"
                            }
                        }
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
    mut model_max_retries_input: Signal<String>,
    mut model_max_context_tokens_input: Signal<String>,
    mut model_max_completion_tokens_input: Signal<String>,
    mut model_parallel_tool_calls: Signal<bool>,
    mut model_is_default: Signal<bool>,
) {
    selected_model_id.set(String::new());
    model_name_input.set(String::new());
    model_api_model_input.set(String::new());
    model_max_retries_input.set("20".to_string());
    model_max_context_tokens_input.set("128000".to_string());
    model_max_completion_tokens_input.set("1024".to_string());
    model_parallel_tool_calls.set(true);
    let provider_has_models = model_rows
        .iter()
        .any(|model| model.provider_id == provider_id);
    model_is_default.set(!provider_has_models);
}

#[allow(clippy::too_many_arguments)]
#[component]
fn ModelListItem(
    model: ModelRow,
    selected_model_id: Signal<String>,
    model_name_input: Signal<String>,
    model_api_model_input: Signal<String>,
    model_max_retries_input: Signal<String>,
    model_max_context_tokens_input: Signal<String>,
    model_max_completion_tokens_input: Signal<String>,
    model_parallel_tool_calls: Signal<bool>,
    model_is_default: Signal<bool>,
    on_delete_model: EventHandler<String>,
) -> Element {
    let id = model.id.clone();
    let name = model.name.clone();
    let api_model = model.api_model.clone();
    let max_retries = model.max_retries.to_string();
    let max_context_tokens = model.max_context_tokens.to_string();
    let max_completion_tokens = model.max_completion_tokens.to_string();
    let parallel_tool_calls = model.parallel_tool_calls.unwrap_or(true);
    let is_default = model.is_default;
    let selected = selected_model_id() == id;

    rsx! {
        div {
            class: if selected { "settings-model-row is-active" } else { "settings-model-row" },
            button {
                class: "settings-model-row-main",
                onclick: move |_| {
                    selected_model_id.set(id.clone());
                    model_name_input.set(name.clone());
                    model_api_model_input.set(api_model.clone());
                    model_max_retries_input.set(max_retries.clone());
                    model_max_context_tokens_input.set(max_context_tokens.clone());
                    model_max_completion_tokens_input.set(max_completion_tokens.clone());
                    model_parallel_tool_calls.set(parallel_tool_calls);
                    model_is_default.set(is_default);
                },
                div { class: "min-w-0 flex-1",
                    div { class: "flex min-w-0 items-center gap-2",
                        div { class: "truncate text-sm font-medium text-slate-800", "{model.name}" }
                        if model.is_default {
                            span { class: "settings-model-default-badge", "Default" }
                        }
                    }
                    div { class: "truncate text-xs text-stone-500", "{model.api_model}" }
                }
            }
            button {
                class: "settings-model-delete-button",
                title: "Delete model",
                onclick: {
                    let id = model.id.clone();
                    move |_| on_delete_model.call(id.clone())
                },
                "×"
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
                    label { class: "settings-field",
                        span { "Identity" }
                        input {
                            class: "settings-input",
                            value: "{config_string(&config_yaml_input(), &[\"agent\", \"identity\"])}",
                            oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["agent", "identity"], &event.value())),
                        }
                    }
                    label { class: "settings-field",
                        span { "Max facts" }
                        input {
                            class: "settings-input",
                            value: "{config_string(&config_yaml_input(), &[\"agent\", \"max_facts\"])}",
                            oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "max_facts"], &event.value())),
                        }
                    }
                    label { class: "settings-field settings-field-wide",
                        span { "System prompt" }
                        textarea {
                            class: "settings-small-textarea is-tall",
                            value: "{config_string(&config_yaml_input(), &[\"agent\", \"system_prompt\"])}",
                            oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["agent", "system_prompt"], &event.value())),
                        }
                    }
                    div { class: "settings-field settings-field-wide",
                        span { "Rules" }
                        StringListEditor {
                            config_yaml_input,
                            path: &["agent", "rules"],
                            add_label: "Add rule",
                        }
                    }
                }
                details { class: "settings-subsection",
                    summary { "rebuilder" }
                    div { class: "settings-config-grid",
                        label { class: "settings-field settings-field-wide",
                            span { "Model" }
                            ModelSelect {
                                config_yaml_input,
                                model_rows,
                                path: &["agent", "rebuilder", "model"],
                            }
                        }
                        label { class: "settings-field",
                            span { "Identity" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"identity\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["agent", "rebuilder", "identity"], &event.value())),
                            }
                        }
                        label { class: "settings-field",
                            span { "Max facts" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"max_facts\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "max_facts"], &event.value())),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "System prompt" }
                            textarea {
                                class: "settings-small-textarea is-tall",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"system_prompt\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["agent", "rebuilder", "system_prompt"], &event.value())),
                            }
                        }
                        div { class: "settings-field settings-field-wide",
                            span { "Rules" }
                            StringListEditor {
                                config_yaml_input,
                                path: &["agent", "rebuilder", "rules"],
                                add_label: "Add rule",
                            }
                        }
                        label { class: "settings-field",
                            span { "Max builder turns" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"max_builder_turns\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "max_builder_turns"], &event.value())),
                            }
                        }
                        label { class: "settings-field",
                            span { "Target chars" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"target_chars\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "target_chars"], &event.value())),
                            }
                        }
                        label { class: "settings-field",
                            span { "Hard max chars" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"hard_max_chars\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "hard_max_chars"], &event.value())),
                            }
                        }
                        label { class: "settings-field",
                            span { "Schema max goal chars" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"schema\", \"max_goal_chars\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "schema", "max_goal_chars"], &event.value())),
                            }
                        }
                        label { class: "settings-field",
                            span { "Schema max progress chars" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"schema\", \"max_progress_chars\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_number_text(&config_yaml_input(), &["agent", "rebuilder", "schema", "max_progress_chars"], &event.value())),
                            }
                        }
                        label { class: "settings-field settings-field-wide",
                            span { "Artifacts bootstrap working path" }
                            input {
                                class: "settings-input",
                                value: "{config_string(&config_yaml_input(), &[\"agent\", \"rebuilder\", \"artifacts\", \"bootstrap_working_path\"])}",
                                oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["agent", "rebuilder", "artifacts", "bootstrap_working_path"], &event.value())),
                            }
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
            ConfigSection { title: "observability",
                div { class: "settings-config-grid",
                    label { class: "settings-field settings-field-wide",
                        span { "Sqlite path" }
                        input {
                            class: "settings-input",
                            value: "{config_string(&config_yaml_input(), &[\"observability\", \"sqlite_path\"])}",
                            oninput: move |event| config_yaml_input.set(config_set_string(&config_yaml_input(), &["observability", "sqlite_path"], &event.value())),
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
            div { class: "text-xs text-stone-500", "Saved to Data home/config.yaml. Use the fields above to edit this file." }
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
        dialog = dialog.set_directory(current);
    }
    dialog
        .pick_folder()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
}
