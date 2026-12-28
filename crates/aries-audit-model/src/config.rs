//! The validated URL and its credential are one immutable capability. Neither
//! wire data nor a redirect can supply a replacement URL or header.
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use reqwest::{Url, header::HeaderValue};
use serde::Deserialize;

use crate::Protocol;

const OFFICIAL: &str = "https://api.openai.com/v1/responses";
const OPENAI_KEY: &str = "ARIES_OPENAI_API_KEY";
const COMPAT_KEY: &str = "ARIES_AUDIT_COMPAT_KEY";
const COMPAT_ENDPOINT: &str = "ARIES_AUDIT_COMPAT_ENDPOINT";
const MAX_BYTES: u64 = 16_384;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    provider: String,
    model: String,
    endpoint: String,
    #[serde(default, deserialize_with = "key_reference")]
    key_env: String,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
    #[serde(default = "default_limit")]
    max_output_tokens: u32,
}

// Only omission can mean anonymous loopback. Null, empty strings and
// references to unrelated process variables are never valid settings.
fn key_reference<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let name = String::deserialize(input)?;
    match name.as_str() {
        OPENAI_KEY | COMPAT_KEY => Ok(name),
        _ => Err(serde::de::Error::custom("invalid key reference")),
    }
}

fn default_timeout() -> u64 {
    30_000
}
fn default_limit() -> u32 {
    256
}

// Intentionally no Debug, Serialize, public constructor or field setters.
pub struct Config {
    pub(crate) provider: &'static str,
    pub(crate) protocol: Protocol,
    pub(crate) endpoint: Url,
    pub(crate) model: String,
    pub(crate) authorization: Option<HeaderValue>,
    pub(crate) timeout: Duration,
    pub(crate) max_output_tokens: u32,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, &'static str> {
        const INPUT: &str = "expected a readable regular model config file (max 16384 bytes)";
        let metadata = path.symlink_metadata().map_err(|_| INPUT)?;
        if !metadata.is_file() || metadata.len() > MAX_BYTES {
            return Err(INPUT);
        }
        let mut text = String::new();
        File::open(path)
            .and_then(|file| file.take(MAX_BYTES + 1).read_to_string(&mut text))
            .map_err(|_| INPUT)?;
        Self::parse(&text, |name| std::env::var(name).ok())
    }

    pub(super) fn parse(
        text: &str,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, &'static str> {
        const INVALID: &str = "expected a strict JSON model config (provider, model, endpoint and optional key_env, timeout_ms, max_output_tokens)";
        if text.len() > MAX_BYTES as usize
            || !text
                .trim_start_matches('\u{feff}')
                .trim_start()
                .starts_with('{')
        {
            return Err(INVALID);
        }
        let settings: Settings =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| INVALID)?;
        let Settings {
            provider,
            endpoint,
            model,
            key_env,
            timeout_ms,
            max_output_tokens,
        } = settings;
        if !(1..=120_000).contains(&timeout_ms) || !(16..=4096).contains(&max_output_tokens) {
            return Err("timeout_ms must be 1..120000 and max_output_tokens 16..4096");
        }
        if !model
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
            || model.len() > 128
            || model.contains("..")
            || model.starts_with("sk-")
            || !model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./:-".contains(&b))
        {
            return Err("invalid model identifier");
        }
        let (url, local) = destination(&endpoint)?;
        let (provider, protocol, credential) = match provider.as_str() {
            "openai-responses" if endpoint == OFFICIAL && key_env == OPENAI_KEY => {
                ("openai-responses", Protocol::Responses, Some(OPENAI_KEY))
            }
            "loopback-responses" if local && url.path() == "/v1/responses" => (
                "loopback-responses",
                Protocol::Responses,
                compat_key(&key_env, local, &endpoint, &env)?,
            ),
            "openai-chat" if url.path().ends_with("/chat/completions") => (
                "openai-chat",
                Protocol::Chat,
                compat_key(&key_env, local, &endpoint, &env)?,
            ),
            _ => return Err("invalid provider, endpoint or key_env combination"),
        };
        let authorization = credential
            .map(|name| {
                let key = env(name).ok_or("required Aries credential not set")?;
                if key.is_empty()
                    || key.len() > 4096
                    || !key.bytes().all(|b| b.is_ascii_graphic())
                    || model.contains(&key)
                    || endpoint.contains(&key)
                {
                    return Err("invalid Aries credential");
                }
                let mut header = HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| "invalid Aries credential")?;
                header.set_sensitive(true);
                Ok(header)
            })
            .transpose()?;
        Ok(Self {
            provider,
            protocol,
            endpoint: url,
            model,
            authorization,
            timeout: Duration::from_millis(timeout_ms),
            max_output_tokens,
        })
    }
}

fn compat_key(
    name: &str,
    local: bool,
    endpoint: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<&'static str>, &'static str> {
    if name.is_empty() && local {
        return Ok(None);
    }
    if name != COMPAT_KEY || env(COMPAT_ENDPOINT).as_deref() != Some(endpoint) {
        return Err(
            "compatible credential requires an independent exact ARIES_AUDIT_COMPAT_ENDPOINT binding",
        );
    }
    Ok(Some(COMPAT_KEY))
}

fn destination(raw: &str) -> Result<(Url, bool), &'static str> {
    const BAD: &str = "expected a canonical HTTPS model endpoint (HTTP only on numeric loopback)";
    let url = Url::parse(raw).map_err(|_| BAD)?;
    // Compare serialized form too: URL parsing can normalize numeric IPs,
    // control characters, dot segments, escaped hosts or backslashes.
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if raw.len() > 512
        || raw != url.as_str()
        || !url.has_host()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.contains(['@', '%', '\\'])
        || url.path().contains("//")
        || !url
            .path()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
        || !(url.scheme() == "https" || (url.scheme() == "http" && local))
    {
        return Err(BAD);
    }
    Ok((url, local))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn official_key_is_only_resolved_for_the_pinned_url() {
        let mut v = json!({"provider":"openai-responses", "endpoint":OFFICIAL, "model":"synthetic", "key_env":OPENAI_KEY});
        let config = Config::parse(&v.to_string(), |name| {
            assert_eq!(name, OPENAI_KEY);
            Some("test-value".into())
        })
        .unwrap();
        assert!(config.authorization.unwrap().is_sensitive());
        assert!(Config::parse(&v.to_string(), |_| None).is_err());
        for url in [
            "https://api.openai.com.invalid/v1/responses",
            "https://api.openai.com:443/v1/responses",
            "http://127.0.0.1/v1/responses",
        ] {
            v["endpoint"] = json!(url);
            assert!(Config::parse(&v.to_string(), |_| panic!()).is_err());
        }
        for (provider, url) in [
            ("loopback-responses", "http://127.0.0.1/v1/responses"),
            ("openai-chat", "https://example.invalid/chat/completions"),
        ] {
            v["provider"] = json!(provider);
            v["endpoint"] = json!(url);
            assert!(Config::parse(&v.to_string(), |_| panic!()).is_err());
        }
    }

    #[test]
    fn rejects_ambiguous_or_plaintext_destinations() {
        for url in [
            "http://localhost/",
            "http://0.0.0.0/",
            "http://127.1/",
            "http://2130706433/",
            "http://127.0.0.1.invalid/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1@evil.invalid/",
            "https://user@x/",
            "https://x/a/../b",
            "https://x/?key",
            "https://x/#x",
            "https://x/%2F",
            "https://x/\\a",
            "file:///a",
        ] {
            assert!(destination(url).is_err(), "{url}");
        }
        assert!(
            destination("http://[::1]:8080/v1/chat/completions")
                .unwrap()
                .1
        );
    }

    #[test]
    fn strict_settings_and_independent_credential_binding() {
        let url = "https://example.invalid/custom/chat/completions";
        let mut v = json!({"provider":"openai-chat", "endpoint":url,"model":"local:name"});
        assert!(Config::parse(&v.to_string(), |_| panic!()).is_err());
        v["key_env"] = json!(COMPAT_KEY);
        assert!(
            Config::parse(&v.to_string(), |name| {
                assert_eq!(name, COMPAT_ENDPOINT);
                Some("other".into())
            })
            .is_err()
        );
        let env = |name: &str| {
            Some(
                if name == COMPAT_ENDPOINT {
                    url
                } else {
                    "test-value"
                }
                .into(),
            )
        };
        assert!(Config::parse(&v.to_string(), env).is_ok());
        for (k, value) in [
            ("key_env", json!("")),
            ("key_env", json!("OPENAI_API_KEY")),
            ("model", json!("../a")),
            ("model", json!("a\n")),
            ("api_key", json!("forbidden")),
            ("max_output_tokens", json!(4097)),
            ("timeout_ms", json!(0)),
            ("provider", json!("unknown")),
        ] {
            let mut copy = v.clone();
            copy[k] = value;
            assert!(Config::parse(&copy.to_string(), |_| panic!()).is_err());
        }
        let duplicate = v.to_string().replacen('{', "{\"model\":\"duplicate\",", 1);
        assert!(Config::parse(&duplicate, |_| panic!()).is_err());
    }
}
