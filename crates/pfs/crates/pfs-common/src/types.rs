use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pid(pub u128);

pub fn format_pid(pid: Pid) -> String {
    format!("{:032x}", pid.0)
}

pub fn parse_pid(s: &str) -> Result<Pid, String> {
    let s = s.trim();
    let s = s.strip_prefix("0x").unwrap_or(s);
    let s = s.strip_prefix("0X").unwrap_or(s);
    if s.is_empty() {
        return Err("pid cannot be empty".to_string());
    }
    if !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("pid must be hexadecimal".to_string());
    }
    u128::from_str_radix(s, 16)
        .map(Pid)
        .map_err(|e| format!("invalid pid: {e}"))
}

impl std::fmt::Display for Pid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&format_pid(*self))
    }
}

impl Serialize for Pid {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&format_pid(*self))
    }
}

impl<'de> Deserialize<'de> for Pid {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct PidVisitor;

        impl<'de> serde::de::Visitor<'de> for PidVisitor {
            type Value = Pid;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a hexadecimal pid string or legacy numeric pid")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                parse_pid(value).map_err(E::custom)
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(Pid(value as u128))
            }

            fn visit_u128<E>(self, value: u128) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                Ok(Pid(value))
            }
        }

        deserializer.deserialize_any(PidVisitor)
    }
}

/// Process state
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProcessState {
    Running,
    Exited,
    Killed,
    Error,
}

/// Process status written to the `status` file
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStatus {
    pub pid: Pid,
    pub os_pid: u32,
    pub state: ProcessState,
    pub exit_code: Option<i32>,
    pub start_time: DateTime<Utc>,
    pub end_time: Option<DateTime<Utc>>,
    #[serde(rename = "proc_base", alias = "group")]
    pub proc_base: String,
    pub signal: Option<String>,
}

/// PTY size
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PtySize {
    pub rows: u16,
    pub cols: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        Self { rows: 24, cols: 80 }
    }
}

/// Summary of a process for list display
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: Pid,
    pub name: String,
    pub command: Vec<String>,
    pub state: ProcessState,
    pub exit_code: Option<i32>,
    pub start_time: DateTime<Utc>,
    pub end_time: Option<DateTime<Utc>>,
    #[serde(rename = "proc_base", alias = "group")]
    pub proc_base: String,
    pub proc_dir: String,
    pub os_pid: u32,
}

/// Spawn request parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnArgs {
    pub exe: String,
    pub args: Vec<String>,
    pub envs: Vec<(String, String)>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub rows: u16,
    pub cols: u16,
}

impl Default for SpawnArgs {
    fn default() -> Self {
        Self {
            exe: String::new(),
            args: Vec::new(),
            envs: Vec::new(),
            cwd: None,
            name: None,
            rows: 24,
            cols: 80,
        }
    }
}
