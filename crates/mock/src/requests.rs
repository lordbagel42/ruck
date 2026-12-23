//! What clients asked the workspace, in a form that two clients can be compared by.
//!
//! IDs, times and random keys become names such as `<channel>`. A token is never kept.

use serde_json::{Map, Value, json};

/// The requests since the last look, once somebody looks.
#[derive(Default)]
pub struct Record {
    on: bool,
    seen: Vec<Value>,
}

impl Record {
    /// Keeps a request. `params` may hold JSON as text.
    pub fn add<'a>(
        &mut self,
        method: &str,
        params: impl IntoIterator<Item = (&'a String, &'a Value)>,
    ) {
        if !self.on {
            return;
        }
        let params: Map<String, Value> = params
            .into_iter()
            .filter(|(name, _)| *name != "token")
            .map(|(name, value)| (name.clone(), plain(value)))
            .collect();
        self.seen.push(json!({"method": method, "params": params}));
    }

    /// Gives the requests since the last call. The first call starts the record.
    pub fn take(&mut self) -> Vec<Value> {
        self.on = true;
        std::mem::take(&mut self.seen)
    }
}

/// A value without what differs between two runs.
fn plain(value: &Value) -> Value {
    match value {
        Value::String(text) => {
            let nested = text
                .starts_with(['{', '['])
                .then(|| serde_json::from_str(text));
            match nested {
                Some(Ok(nested)) => json!({ "json": plain(&nested) }),
                _ => plain_text(text).into(),
            }
        }
        Value::Array(items) => items.iter().map(plain).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| (plain_text(name), plain(value)))
            .collect(),
        Value::Number(number) => match number.as_f64() {
            Some(n) if n >= 1e12 => "<number of milliseconds>".into(),
            Some(n) if n >= 1e9 => "<number of seconds>".into(),
            _ => value.clone(),
        },
        _ => value.clone(),
    }
}

fn plain_text(text: &str) -> String {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    if let Some((secs, micros)) = text.split_once('.')
        && secs.len() == 10
        && digits(secs)
        // A message that Slack does not have yet has an `x` in its time.
        && digits(micros.trim_start_matches('x'))
    {
        return if micros.len() == 6 { "<ts>" } else { "<time>" }.to_owned();
    }
    if digits(text) && matches!(text.len(), 10 | 13) {
        return if text.len() == 10 {
            "<seconds>"
        } else {
            "<milliseconds>"
        }
        .to_owned();
    }
    if let Some(ms) = text.strip_prefix("web-").filter(|ms| digits(ms)) {
        return format!("web-{}", plain_text(ms));
    }
    if text
        .strip_prefix("Fs")
        .is_some_and(|id| id.len() > 2 && digits(id))
    {
        return "<section>".to_owned();
    }
    let hex = |part: &str| part.bytes().all(|c| c.is_ascii_hexdigit());
    let parts: Vec<_> = text.split('-').collect();
    if parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| hex(p)) {
        return "<uuid>".to_owned();
    }
    let id = text.len() >= 4
        && text.bytes().any(|c| c.is_ascii_digit())
        && text
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let kind = match text.as_bytes().first() {
        Some(b'C' | b'D' | b'G') if id => "channel",
        Some(b'U' | b'W') if id => "user",
        Some(b'F') if id => "file",
        Some(b'T') if id => "team",
        Some(b'A' | b'B') if id => "app",
        Some(b'R') if id => "record",
        _ => return text.to_owned(),
    };
    format!("<{kind}>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_keeps_the_shape_of_a_request_and_no_secrets() {
        let mut record = Record::default();
        let params = json!({
            "token": "xoxc-1", "channel": "C0001GENERAL", "ts": "1700000000.000100", "limit": "28",
            "blocks": "[{\"type\":\"rich_text\",\"at\":1700000000000}]",
            "client_msg_id": "0f0e0d0c-0b0a-4908-8706-050403020100",
        });
        let send = |record: &mut Record| record.add("m", params.as_object().unwrap());
        send(&mut record);
        assert!(record.take().is_empty(), "nobody looked yet");
        send(&mut record);
        assert_eq!(
            record.take(),
            [json!({"method": "m", "params": {
                "channel": "<channel>", "ts": "<ts>", "limit": "28", "client_msg_id": "<uuid>",
                "blocks": {"json": [{"type": "rich_text", "at": "<number of milliseconds>"}]},
            }})]
        );
        assert!(record.take().is_empty());
    }
}
