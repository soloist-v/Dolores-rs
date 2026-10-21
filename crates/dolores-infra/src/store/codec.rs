use dolores_core::commit::{CommitError, CommitResult};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const CODEC_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Envelope<T> {
    codec: String,
    version: u32,
    value: T,
}

pub(super) fn encode<T: Serialize>(value: &T) -> CommitResult<String> {
    serde_json::to_string(&Envelope {
        codec: "dolores-rig-0.45".into(),
        version: CODEC_VERSION,
        value,
    })
    .map_err(|error| CommitError::Invalid(error.to_string()))
}

pub(super) fn decode<T: DeserializeOwned>(value: &str) -> CommitResult<T> {
    // Check the envelope before decoding a potentially incompatible SDK value.
    let envelope: Envelope<serde_json::Value> = serde_json::from_str(value)
        .map_err(|error| CommitError::Corrupt(format!("invalid codec envelope: {error}")))?;
    if envelope.version != CODEC_VERSION || envelope.codec != "dolores-rig-0.45" {
        return Err(CommitError::Corrupt(format!(
            "unsupported codec {} version {}",
            envelope.codec, envelope.version
        )));
    }
    serde_json::from_value(envelope.value)
        .map_err(|error| CommitError::Corrupt(format!("invalid persisted value: {error}")))
}
