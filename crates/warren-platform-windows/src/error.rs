//! Errors from the Windows platform layer.

/// Everything that can go wrong while Warren touches the system. The
/// messages are shown to the user, so they say what happened in plain words.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("virtual desktops: {0}")]
    Desktop(String),
    #[error("could not start {program}")]
    Launch {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} started, but no window appeared")]
    NoWindow(String),
    #[error(
        "{0} is already open on another desktop and did not open a new window. It stays where it is."
    )]
    SingleWindow(String),
    #[error("{what} failed: {detail}")]
    Command { what: String, detail: String },
    #[error("{what} did not finish within {seconds} s")]
    Timeout { what: String, seconds: u64 },
    #[error("no default browser found")]
    NoBrowser,
    #[error("tunnel: {0}")]
    Tunnel(String),
    #[error("{0} is not supported yet")]
    Unsupported(String),
}
