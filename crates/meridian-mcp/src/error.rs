use serde_json::{Value, json};

/// What went wrong with a tool call, for Claude to act on.
#[derive(Debug)]
pub struct Error {
    /// The only part that is kept in `tool_calls`, so it never has content of the user.
    pub kind: &'static str,
    pub message: String,
    /// Further fields of the result.
    pub details: Value,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Error { kind, message: message.into(), details: json!({}) }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Error::new("invalid_input", message)
    }

    pub fn into_json(self) -> Value {
        let mut out = json!({ "error": self.kind, "message": self.message });
        if let (Value::Object(out), Value::Object(details)) = (&mut out, self.details) {
            out.extend(details);
        }
        out
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The engine only fails on what it is given.
impl From<meridian::Error> for Error {
    fn from(e: meridian::Error) -> Self {
        Error::invalid(e.to_string())
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::new("storage", e.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new("storage", e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::new("storage", e.to_string())
    }
}
