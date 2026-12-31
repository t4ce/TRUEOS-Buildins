//! Rust-backed forgiving Base64 (`atob`/`btoa`) and `data:` URL decoding.
use alloc::{string::{String, ToString}, vec::Vec};
use base64::{
    Engine as _,
    alphabet::STANDARD as STANDARD_ALPHABET,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};
use hull_quickjs::Engine;
use serde_json::{Value, json};

const MAX_CODEC_BYTES: usize = 4 * 1024 * 1024;

const FORGIVING_NO_PAD: GeneralPurpose = GeneralPurpose::new(
    &STANDARD_ALPHABET,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

/// Encode a Latin-1 byte string (`U+0000..=U+00FF` per code point) to Base64.
pub(crate) fn encode_btoa(text: &str) -> Result<String, ()> {
    if text.len() > MAX_CODEC_BYTES * 3 {
        return Err(());
    }
    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if code > 0xFF {
            return Err(());
        }
        bytes.push(code as u8);
    }
    Ok(STANDARD.encode(&bytes))
}

/// Decode a WHATWG forgiving-Base64 string into a Latin-1 byte string.
pub(crate) fn decode_atob(text: &str) -> Result<String, ()> {
    if text.len() > MAX_CODEC_BYTES * 2 {
        return Err(());
    }
    let mut clean: Vec<u8> = text
        .bytes()
        .filter(|b| !matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' '))
        .collect();
    if clean.len() % 4 == 0 {
        for _ in 0..2 {
            if clean.last() == Some(&b'=') {
                clean.pop();
            } else {
                break;
            }
        }
    }
    if clean.len() % 4 == 1 {
        return Err(());
    }
    let bytes = FORGIVING_NO_PAD.decode(&clean).map_err(|_| ())?;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(byte));
    }
    Ok(out)
}

/// Decode a `data:[<mediatype>][;base64],<data>` URL into `(media_type, bytes)`.
#[allow(dead_code)]
pub(crate) fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if data.len() > MAX_CODEC_BYTES * 2 {
        return None;
    }
    let (media_type, is_base64) = match meta.strip_suffix(";base64") {
        Some(prefix) => (prefix, true),
        None => (meta, false),
    };
    let media_type = if media_type.is_empty() {
        String::from("text/plain;charset=US-ASCII")
    } else {
        String::from(media_type)
    };
    let bytes = if is_base64 {
        let mut clean: Vec<u8> = data
            .bytes()
            .filter(|b| !matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' '))
            .collect();
        if clean.len() % 4 == 0 {
            for _ in 0..2 {
                if clean.last() == Some(&b'=') {
                    clean.pop();
                } else {
                    break;
                }
            }
        }
        FORGIVING_NO_PAD.decode(&clean).ok()?
    } else {
        percent_decode(data.as_bytes())
    };
    Some((media_type, bytes))
}

#[allow(dead_code)]
fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && i + 2 < input.len()
            && let (Some(hi), Some(lo)) = (hex(input[i + 1]), hex(input[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

#[allow(dead_code)]
fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Install the Rust-backed `__hullBase64` gateway for `javascript_helpers.js`.
pub(crate) fn install(engine: &mut Engine) -> Result<(), String> {
    engine.bind_host_handler("__hullBase64", move |payload| {
        let request: Value = serde_json::from_slice(payload).map_err(|e| e.to_string())?;
        let args = request.as_array().ok_or("Expected Base64 request array")?;
        let op = args.first().and_then(Value::as_str).unwrap_or("");
        let text = args.get(1).and_then(Value::as_str).unwrap_or("");
        let response = match op {
            "btoa" => match encode_btoa(text) {
                Ok(encoded) => json!({ "ok": true, "value": encoded }),
                Err(()) => json!({ "ok": false }),
            },
            "atob" => match decode_atob(text) {
                Ok(decoded) => json!({ "ok": true, "value": decoded }),
                Err(()) => json!({ "ok": false }),
            },
            _ => json!({ "ok": false }),
        };
        serde_json::to_vec(&response).map_err(|e| e.to_string())
    })
}
