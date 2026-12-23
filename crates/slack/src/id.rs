//! Identifiers: interned-by-reference object IDs and message timestamps.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A Slack object ID, such as `C012AB3CD`. Clones share one allocation.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(Arc<str>);

impl Id {
    pub fn new(id: &str) -> Self {
        Self(Arc::from(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for Id {
    fn default() -> Self {
        Self::new("")
    }
}

impl Deref for Id {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Id {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Id {
    fn from(id: &str) -> Self {
        Self::new(id)
    }
}

impl From<String> for Id {
    fn from(id: String) -> Self {
        Self(Arc::from(id))
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

/// A message timestamp in microseconds. Slack writes it as `1712345678.123456`; it is both the
/// time and the message's ID within a channel.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Ts(pub u64);

impl Ts {
    pub const ZERO: Self = Self(0);

    pub fn parse(text: &str) -> Option<Self> {
        let (secs, frac) = text.split_once('.').unwrap_or((text, ""));
        let secs: u64 = secs.parse().ok()?;
        let digits = frac.get(..frac.len().min(6))?;
        let micros = match digits.len() {
            0 => 0,
            n => digits.parse::<u64>().ok()? * 10u64.pow(6 - n as u32),
        };
        Some(Self(secs.checked_mul(1_000_000)?.checked_add(micros)?))
    }

    pub fn secs(self) -> i64 {
        (self.0 / 1_000_000) as i64
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn now() -> Self {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self(elapsed.as_micros() as u64)
    }
}

impl fmt::Display for Ts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:06}", self.0 / 1_000_000, self.0 % 1_000_000)
    }
}

impl fmt::Debug for Ts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl Serialize for Ts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Ts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Slack sends `null`, a number or an empty string where a channel has no timestamp yet.
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(match &value {
            serde_json::Value::String(text) => Self::parse(text),
            serde_json::Value::Number(number) => number.as_u64().map(|secs| Self(secs * 1_000_000)),
            _ => None,
        }
        .unwrap_or_default())
    }
}
