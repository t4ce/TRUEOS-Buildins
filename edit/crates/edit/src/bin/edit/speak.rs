//! Read selections through an already running ptts service.

use stdext::platform::prelude::*;

const MAX_TEXT: usize = 16 * 1024;

fn speech_body(bytes: &[u8]) -> Result<Option<String>, String> {
    let text = stdext::platform::str::from_utf8(bytes)
        .map_err(|_| String::from("Speak: selection is not valid UTF-8"))?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    if text.len() > MAX_TEXT {
        return Err(String::from("Speak: selection exceeds the 16 KiB ptts limit"));
    }
    Ok(Some(serde_json::json!({"text": text, "intro": "starttalk"}).to_string()))
}

fn ready(bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    value["protocol"] == "ptts-v1"
        && value["ready"] == true
        && value["tts"] == true
        && value["turn_cues"] == true
}

#[cfg(target_os = "trueos")]
mod native {
    use super::*;
    use stdext::platform::time::Duration;
    use trueos::netfs;

    const BASE: &str = "http://127.0.0.1:9773";
    const RESPONSE_LIMIT: usize = 16 * 1024;
    const REQUEST_TIMEOUT_MS: u32 = 185_000;

    struct Operation(u32);

    impl Drop for Operation {
        fn drop(&mut self) {
            let _ = netfs::fetch_bytes_discard(self.0);
        }
    }

    enum Phase {
        Health(String),
        Speech,
        Done,
    }

    #[derive(Default)]
    pub struct SpeechState {
        pending: Option<(Operation, Phase)>,
    }

    impl SpeechState {
        pub fn start(&mut self, text: &[u8]) -> Result<(), String> {
            let Some(body) = speech_body(text)? else { return Ok(()) };
            if self.pending.is_some() {
                return Err(String::from("Speak: a selection is already being spoken"));
            }
            let url = format!("{BASE}/health");
            let id = netfs::fetch_bytes_with_options(url.as_bytes(), 10_000, RESPONSE_LIMIT)
                .map_err(|code| format!("Speak: could not check ptts ({code})"))?;
            self.pending = Some((Operation(id), Phase::Health(body)));
            Ok(())
        }

        pub fn read_timeout(&self, timeout: Duration) -> Duration {
            if self.pending.is_some() { timeout.min(Duration::from_millis(100)) } else { timeout }
        }

        pub fn poll(&mut self) -> Result<(), String> {
            let Some((operation, phase)) = self.pending.take() else { return Ok(()) };
            match netfs::fetch_bytes_result_len(operation.0) {
                Err(-8) => {
                    self.pending = Some((operation, phase));
                    return Ok(());
                }
                Err(code) => return Err(format!("Speak: ptts request failed ({code})")),
                Ok(_) => {}
            }
            let response = netfs::fetch_bytes_read_bounded(operation.0, RESPONSE_LIMIT)
                .map_err(|code| format!("Speak: could not read ptts response ({code})"))?;
            match phase {
                Phase::Health(body) => {
                    if !ready(&response) {
                        return Err(String::from("Speak: ptts is not ready or does not support turn cues"));
                    }
                    self.post("/speech", &body, Phase::Speech)?;
                }
                Phase::Speech => self.post("/cue", r#"{"cue":"done"}"#, Phase::Done)?,
                Phase::Done => {}
            }
            Ok(())
        }

        fn post(&mut self, path: &str, body: &str, phase: Phase) -> Result<(), String> {
            let url = format!("{BASE}{path}");
            let id = netfs::fetch_post_json_bytes_with_timeout(
                url.as_bytes(), body.as_bytes(), None, REQUEST_TIMEOUT_MS,
            ).map_err(|code| format!("Speak: could not submit ptts request ({code})"))?;
            self.pending = Some((Operation(id), phase));
            Ok(())
        }
    }
}

#[cfg(target_os = "trueos")]
pub use native::SpeechState;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_preserved_and_json_encoded() {
        let body = speech_body("Hello \"world\"\nGrüße".as_bytes()).unwrap().unwrap();
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["text"], "Hello \"world\"\nGrüße");
        assert_eq!(json["intro"], "starttalk");
        assert_eq!(speech_body(b" \t\n").unwrap(), None);
        assert!(speech_body(&[0xff]).is_err());
        assert!(speech_body(&vec![b'a'; MAX_TEXT + 1]).is_err());
    }

    #[test]
    fn health_requires_the_real_capabilities() {
        assert!(ready(br#"{"ready": true, "tts": true, "turn_cues": true, "protocol": "ptts-v1"}"#));
        assert!(!ready(br#"{"ready": true, "tts": true, "protocol": "ptts-v1"}"#));
        assert!(!ready(br#"{"ready": false, "tts": true, "turn_cues": true, "protocol": "ptts-v1"}"#));
        assert!(!ready(b"not json"));
    }

    #[test]
    fn reading_selection_does_not_change_the_document() {
        let mut buffer = edit::buffer::TextBuffer::new(true).unwrap();
        buffer.write_raw("Hello Grüße".as_bytes());
        buffer.select_all();
        let generation = buffer.generation();
        let selection = buffer.selected_text().unwrap();
        assert_eq!(selection, "Hello Grüße".as_bytes());
        assert!(buffer.has_selection());
        assert_eq!(buffer.generation(), generation);
    }
}
