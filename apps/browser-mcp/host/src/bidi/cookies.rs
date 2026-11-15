use dolores_browser::BrowserError;
use serde_json::{Value, json};

pub fn descriptor(
    mut cookie: Value,
    url: Option<&str>,
    setting: bool,
) -> Result<Value, BrowserError> {
    let object = cookie
        .as_object_mut()
        .ok_or_else(|| BrowserError::invalid("cookie must be an object"))?;
    let location = object
        .remove("url")
        .and_then(|value| value.as_str().map(str::to_owned))
        .or_else(|| url.map(str::to_owned));
    if let Some(location) = location {
        let url = parse_url(&location)?;
        object
            .entry("domain")
            .or_insert(json!(url.host_str().unwrap()));
        if setting {
            let path = url
                .path()
                .rsplit_once('/')
                .map(|(path, _)| path)
                .filter(|path| !path.is_empty())
                .unwrap_or("/");
            object.entry("path").or_insert(json!(path));
        }
    }
    if setting {
        if let Some(value) = object
            .get("value")
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            object.insert("value".into(), json!({"type":"string","value":value}));
        }
        if let Some(expiry) = object.remove("expirationDate") {
            object.insert("expiry".into(), expiry);
        }
        if object
            .get("sameSite")
            .is_some_and(|value| value == "no_restriction")
        {
            object.insert("sameSite".into(), json!("none"));
        }
        if object
            .get("sameSite")
            .is_some_and(|value| value == "unspecified")
        {
            object.remove("sameSite");
        }
    }
    Ok(cookie)
}

pub fn normalize(mut response: Value, url: Option<&str>) -> Result<Value, BrowserError> {
    let url = url.map(parse_url).transpose()?;
    if let Some(cookies) = response["cookies"].as_array_mut() {
        if let Some(url) = url {
            cookies.retain(|cookie| matches_url(cookie, &url));
        }
        for cookie in cookies {
            if cookie["value"]["type"] == "string" {
                cookie["value"] = cookie["value"]["value"].clone();
            }
            if let Some(object) = cookie.as_object_mut() {
                if let Some(expiry) = object.remove("expiry") {
                    object.insert("expirationDate".into(), expiry);
                }
                if object.get("sameSite").is_some_and(|value| value == "none") {
                    object.insert("sameSite".into(), json!("no_restriction"));
                }
            }
        }
    }
    Ok(response)
}

fn parse_url(url: &str) -> Result<reqwest::Url, BrowserError> {
    let parsed =
        reqwest::Url::parse(url).map_err(|error| BrowserError::invalid(error.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(BrowserError::invalid("Cookie URL must use HTTP(S)"));
    }
    Ok(parsed)
}

fn matches_url(cookie: &Value, url: &reqwest::Url) -> bool {
    let host = url.host_str().unwrap_or("");
    let domain = cookie["domain"].as_str().unwrap_or("");
    let host_matches =
        domain.trim_start_matches('.') == host || domain.starts_with('.') && host.ends_with(domain);
    let path = cookie["path"].as_str().unwrap_or("/");
    let path_matches = url.path() == path
        || url.path().starts_with(path)
            && (path.ends_with('/') || url.path().as_bytes().get(path.len()) == Some(&b'/'));
    host_matches && path_matches && (cookie["secure"] != true || url.scheme() == "https")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_urls_are_applied_and_values_are_normalized() {
        let cookie = descriptor(json!({"url":"https://example.com/account/page","name":"session","value":"secret","sameSite":"no_restriction"}), None, true).unwrap();
        assert_eq!(cookie["domain"], "example.com");
        assert_eq!(cookie["path"], "/account");
        assert_eq!(cookie["value"], json!({"type":"string","value":"secret"}));
        let response = json!({"cookies":[
            {"domain":".example.com","path":"/account","secure":true,"value":{"type":"string","value":"a"}},
            {"domain":"other.example.com","path":"/","value":{"type":"string","value":"b"}},
            {"domain":"example.com","path":"/accounts","value":{"type":"string","value":"c"}}
        ]});
        let response = normalize(response, Some("https://example.com/account/page")).unwrap();
        assert_eq!(response["cookies"].as_array().unwrap().len(), 1);
        assert_eq!(response["cookies"][0]["value"], "a");
    }
}
