//! A UUID, serialised the way Swift's `Foundation.UUID` does: an uppercase, hyphenated string.
//!
//! The model carries its own fifteen-line type rather than a dependency, because the only thing the
//! editor needs is a value that round-trips through a `.room` file and compares by value. A random
//! one is drawn from the standard library's random seed, so no crate is pulled in for entropy.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

/// A universally unique identifier, as Swift stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uuid([u8; 16]);

impl Uuid {
    /// The nil UUID, `00000000-0000-0000-0000-000000000000`.
    pub const NIL: Uuid = Uuid([0; 16]);

    /// A new random (version 4) identifier.
    pub fn new() -> Uuid {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let mut bytes = [0_u8; 16];
        // Two independent sources: the standard library's per-process random seed, which differs
        // between processes, and a counter, which differs within one.
        let mut hasher = RandomState::new().build_hasher();
        let seed = COUNTER.fetch_add(1, Ordering::Relaxed);
        hasher.write_u64(seed);
        hasher.write_u64(std::process::id() as u64);
        let a = hasher.finish();
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(a ^ seed.rotate_left(17));
        let b = hasher.finish();
        bytes[..8].copy_from_slice(&a.to_be_bytes());
        bytes[8..].copy_from_slice(&b.to_be_bytes());
        // The version and variant bits, as version 4 requires.
        bytes[6] = (bytes[6] & 0x0F) | 0x40;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        Uuid(bytes)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Uuid {
        Uuid(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Parses `8-4-4-4-12`, in either case.
    pub fn parse(text: &str) -> Option<Uuid> {
        let hex: Vec<u8> = text
            .bytes()
            .filter(|b| *b != b'-')
            .map(|b| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            })
            .collect::<Option<Vec<u8>>>()?;
        if hex.len() != 32 {
            return None;
        }
        let mut bytes = [0_u8; 16];
        for (i, pair) in hex.chunks(2).enumerate() {
            bytes[i] = (pair[0] << 4) | pair[1];
        }
        Some(Uuid(bytes))
    }
}

impl Default for Uuid {
    fn default() -> Self {
        Uuid::NIL
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        )
    }
}

impl serde::Serialize for Uuid {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.to_string())
    }
}

impl<'de> serde::Deserialize<'de> for Uuid {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Uuid, D::Error> {
        let text = String::deserialize(deserializer)?;
        Uuid::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a UUID: {text}")))
    }
}

#[cfg(test)]
mod tests {
    use super::Uuid;

    #[test]
    fn round_trips_through_text() {
        let id = Uuid::new();
        let text = id.to_string();
        assert_eq!(text.len(), 36);
        assert_eq!(Uuid::parse(&text), Some(id));
        assert_eq!(Uuid::parse(&text.to_lowercase()), Some(id));
        assert_ne!(Uuid::new(), Uuid::new());
    }
}
