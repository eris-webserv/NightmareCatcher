use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BuildInfo {
    pub code: String,
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
}

impl BuildInfo {
    pub fn new(code: impl Into<String>, flags: &[&str]) -> Self {
        Self { code: code.into(), flags: flags.iter().map(|flag| (*flag).into()).collect(), expires: None }
    }

    pub fn has(&self, flag: &str) -> bool { self.flags.iter().any(|value| value == flag) }

    pub fn print(&self) {
        let mut info = serde_json::to_value(self).expect("serializable build info");
        info["version"] = self.to_string().into();
        println!("{info}");
    }
}

pub const EXPIRED_TITLE: &str = "Build Expired";
pub const EXPIRED: &str = "Your build has expired. Please download a new build from the BYOLD website.";

pub fn expiry_date(expires: u64) -> String {
    i64::try_from(expires.saturating_sub(1)).ok().and_then(|at| time::OffsetDateTime::from_unix_timestamp(at).ok())
        .map_or_else(|| "an unknown date".into(), |at| at.date().to_string())
}

pub fn remaining(expires: u64) -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    expires.saturating_sub(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs())
}

pub const fn expiry(raw: &str) -> u64 {
    match u64::from_str_radix(raw, 10) {
        Ok(seconds) => seconds,
        Err(_) => panic!("BYOLD_EXPIRES must be a Unix timestamp in seconds"),
    }
}

impl std::fmt::Display for BuildInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "v{}[{}]", self.code, self.flags.join(","))
    }
}

#[macro_export]
macro_rules! flags {
    ($($feature:literal),* $(,)?) => {
        &[$(#[cfg(feature = $feature)] $feature),*]
    };
}
