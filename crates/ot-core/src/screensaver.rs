//! The TV's screensaver request (tvpower `registerScreenSaverRequest`), read as Stremio Origin's `ssreq.h` reads it:
//! whether it says the screensaver is about to start (`"state": "Active"` at the top level) and its timestamp, to be
//! sent back exactly as it came (a number or a string).

/// The timestamp token to answer with (a JSON number, or a string with its quotes) when the request says the
/// screensaver is about to start; `None` for anything else (the subscription's first reply, other states).
pub fn active_timestamp(payload: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(payload).ok()?;
    if let Some(st) = v.get("state") {
        if st.as_str() != Some("Active") {
            return None;
        }
    } else if v.get("returnValue").and_then(|b| b.as_bool()) != Some(true) || v.get("subscribed").is_some() {
        return None;
    }
    match v.get("timestamp")? {
        t @ serde_json::Value::Number(_) => Some(t.to_string()),
        t @ serde_json::Value::String(_) => Some(t.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_active_requests_only() {
        // pretty-printed, as the TV sends it
        let p = "{\n  \"returnValue\": true,\n  \"state\": \"Active\",\n  \"timestamp\": 1764412345678\n}";
        assert_eq!(active_timestamp(p).as_deref(), Some("1764412345678"));
        assert_eq!(active_timestamp(r#"{"state":"Active","timestamp":"abc 12"}"#).as_deref(), Some("\"abc 12\""));
        assert_eq!(active_timestamp(r#"{"returnValue":true,"subscribed":true}"#), None);
        assert_eq!(active_timestamp(r#"{"state":"Inactive","timestamp":1}"#), None);
        assert_eq!(active_timestamp(r#"{"x":{"state":"Active"},"timestamp":1}"#), None);
        assert_eq!(active_timestamp("not json"), None);
    }

    #[test]
    fn webos4_screensaver_request_without_state_is_accepted() {
        assert_eq!(active_timestamp(r#"{"returnValue":true,"timestamp":1764412345678}"#).as_deref(), Some("1764412345678"));
        assert_eq!(active_timestamp(r#"{"returnValue":true,"timestamp":1764412345678,"instantBoot":false}"#).as_deref(), Some("1764412345678"));
        assert_eq!(active_timestamp(r#"{"returnValue":false,"timestamp":1}"#), None);
    }
}
