use serde_yaml::value::{Tag, TaggedValue};
use serde_yaml::{Mapping as YamlMapping, Value as YamlValue};

pub fn config_with_model_id(config: &str, path: &[&str], model_id: &str) -> String {
    config_set_value(config, path, yaml_tagged_id(model_id.trim()))
}

pub fn config_with_no_model(config: &str, path: &[&str]) -> String {
    config_set_value(config, path, yaml_tagged_none())
}

pub fn config_model_id(config: &str, path: &[&str]) -> String {
    let value = parse_config_yaml(config);
    let Some(value) = yaml_get_path(&value, path) else {
        return String::new();
    };
    tagged_model_id(value).unwrap_or_default()
}

pub fn config_string(config: &str, path: &[&str]) -> String {
    let value = parse_config_yaml(config);
    let Some(value) = yaml_get_path(&value, path) else {
        return String::new();
    };
    match value {
        YamlValue::Null => String::new(),
        YamlValue::Bool(value) => value.to_string(),
        YamlValue::Number(value) => value.to_string(),
        YamlValue::String(value) => value.clone(),
        _ => serde_yaml::to_string(value)
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

pub fn config_list(config: &str, path: &[&str]) -> Vec<String> {
    let value = parse_config_yaml(config);
    let Some(YamlValue::Sequence(items)) = yaml_get_path(&value, path) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(YamlValue::as_str)
        .collect::<Vec<_>>()
        .into_iter()
        .map(str::to_string)
        .collect()
}

pub fn config_set_string(config: &str, path: &[&str], text: &str) -> String {
    config_set_value(config, path, YamlValue::String(text.to_string()))
}

pub fn config_update_list_item(config: &str, path: &[&str], index: usize, text: &str) -> String {
    let mut values = config_list(config, path);
    if let Some(value) = values.get_mut(index) {
        *value = text.to_string();
    }
    config_set_string_list(config, path, values)
}

pub fn config_remove_list_item(config: &str, path: &[&str], index: usize) -> String {
    let mut values = config_list(config, path);
    if index < values.len() {
        values.remove(index);
    }
    config_set_string_list(config, path, values)
}

pub fn config_add_list_item(config: &str, path: &[&str]) -> String {
    let mut values = config_list(config, path);
    values.push(String::new());
    config_set_string_list(config, path, values)
}

pub fn config_set_number_text(config: &str, path: &[&str], text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return config_set_value(config, path, YamlValue::Null);
    }
    let parsed = serde_yaml::from_str::<YamlValue>(trimmed)
        .ok()
        .filter(|value| matches!(value, YamlValue::Number(_)))
        .unwrap_or_else(|| YamlValue::String(trimmed.to_string()));
    config_set_value(config, path, parsed)
}

fn config_set_string_list(config: &str, path: &[&str], values: Vec<String>) -> String {
    let values = values
        .into_iter()
        .map(YamlValue::String)
        .collect::<Vec<_>>();
    config_set_value(config, path, YamlValue::Sequence(values))
}

fn config_set_value(config: &str, path: &[&str], next: YamlValue) -> String {
    let mut value = parse_config_yaml(config);
    yaml_set_path(&mut value, path, next);
    serialize_config_yaml(&value).unwrap_or_else(|_| config.to_string())
}

fn parse_config_yaml(config: &str) -> YamlValue {
    serde_yaml::from_str(config).unwrap_or_else(|_| YamlValue::Mapping(YamlMapping::new()))
}

fn serialize_config_yaml(value: &YamlValue) -> anyhow::Result<String> {
    let mut text = serde_yaml::to_string(value)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn yaml_get_path<'a>(value: &'a YamlValue, path: &[&str]) -> Option<&'a YamlValue> {
    let mut current = value;
    for key in path {
        let map = current.as_mapping()?;
        current = map.get(YamlValue::String((*key).to_string()))?;
    }
    Some(current)
}

fn yaml_set_path(value: &mut YamlValue, path: &[&str], next: YamlValue) {
    if path.is_empty() {
        *value = next;
        return;
    }
    if !matches!(value, YamlValue::Mapping(_)) {
        *value = YamlValue::Mapping(YamlMapping::new());
    }
    let mut current = value;
    for key in &path[..path.len() - 1] {
        let map = current.as_mapping_mut().expect("yaml value is mapping");
        current = map
            .entry(YamlValue::String((*key).to_string()))
            .or_insert_with(|| YamlValue::Mapping(YamlMapping::new()));
        if !matches!(current, YamlValue::Mapping(_)) {
            *current = YamlValue::Mapping(YamlMapping::new());
        }
    }
    let map = current.as_mapping_mut().expect("yaml value is mapping");
    map.insert(YamlValue::String(path[path.len() - 1].to_string()), next);
}

fn yaml_tagged_id(model_id: &str) -> YamlValue {
    YamlValue::Tagged(Box::new(TaggedValue {
        tag: Tag::new("Id"),
        value: YamlValue::String(model_id.to_string()),
    }))
}

fn yaml_tagged_none() -> YamlValue {
    YamlValue::Tagged(Box::new(TaggedValue {
        tag: Tag::new("None"),
        value: YamlValue::Null,
    }))
}

fn tagged_model_id(value: &YamlValue) -> Option<String> {
    match value {
        YamlValue::Tagged(tagged) if tag_name(&tagged.tag) == "Id" => {
            tagged.value.as_str().map(str::to_string)
        }
        YamlValue::Mapping(map) => map
            .get(YamlValue::String("Id".to_string()))
            .or_else(|| map.get(YamlValue::String("!Id".to_string())))
            .and_then(YamlValue::as_str)
            .map(str::to_string),
        _ => None,
    }
}

fn tag_name(tag: &Tag) -> String {
    tag.to_string().trim_start_matches('!').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_model_id_from_yaml_tag() {
        let config = r#"
agent:
  model: !Id 018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d
"#;
        assert_eq!(
            config_model_id(config, &["agent", "model"]),
            "018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d"
        );
    }

    #[test]
    fn reads_model_id_from_normalized_mapping() {
        let config = r#"
agent:
  model:
    Id: 018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d
"#;
        assert_eq!(
            config_model_id(config, &["agent", "model"]),
            "018f0c4e-9c2a-7b3a-8d10-1f0f1a2b3c4d"
        );
    }
}
