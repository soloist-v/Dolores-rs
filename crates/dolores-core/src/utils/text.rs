use serde_json::{json, Value};

pub fn stable_text_hash(text: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}")
}

pub fn summarize_text(text: &str, max_preview_chars: usize) -> Value {
    let preview = text.chars().take(max_preview_chars).collect::<String>();
    json!({
        "chars": text.chars().count(),
        "bytes": text.len(),
        "hash": stable_text_hash(text),
        "preview": preview,
        "preview_truncated": text.chars().count() > max_preview_chars,
    })
}
