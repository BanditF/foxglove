//! Capture scope of one conversation, and what each scope allows.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Saved, and memory may be read.
    Standard,
    /// Saved, but no memory reads (and left out of consolidation).
    HistoryOnly,
    /// Nothing durable is written, no memory reads. Lives in RAM for the session.
    Private,
}

impl Scope {
    /// What a new chat with no stored preference gets.
    pub const DEFAULT_NEW: Scope = Scope::Standard;

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Standard => "standard",
            Scope::HistoryOnly => "history_only",
            Scope::Private => "private",
        }
    }

    pub fn parse(s: &str) -> Option<Scope> {
        Some(match s {
            "standard" => Scope::Standard,
            "history_only" => Scope::HistoryOnly,
            "private" => Scope::Private,
            _ => return None,
        })
    }

    pub fn captures(self) -> bool {
        !matches!(self, Scope::Private)
    }

    pub fn reads_memory(self) -> bool {
        matches!(self, Scope::Standard)
    }
}

/// A stored scope as read back. An unrecognised value is kept verbatim and treated as the safe
/// choice: no memory reads, no durable capture, until the user resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedScope {
    Known(Scope),
    Unresolved(String),
}

impl ResolvedScope {
    pub fn from_stored(raw: &str) -> ResolvedScope {
        Scope::parse(raw).map_or_else(|| ResolvedScope::Unresolved(raw.to_string()), Self::Known)
    }

    pub fn captures(&self) -> bool {
        matches!(self, ResolvedScope::Known(s) if s.captures())
    }

    pub fn reads_memory(&self) -> bool {
        matches!(self, ResolvedScope::Known(s) if s.reads_memory())
    }
}
