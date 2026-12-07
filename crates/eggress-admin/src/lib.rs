pub mod client;
pub mod pac;
pub mod reverse;
pub mod routes;
pub mod server;
pub mod static_content;

pub use eggress_config::compile::{PacConfig, StaticRoute};
pub use reverse::{ReverseRegistry, ReverseServerEntry, ReverseServerId};
pub use server::{
    AdminServer, AdminSnapshot, AdminSnapshotProvider, AdminState, ListenerInfo,
    StaticAdminSnapshot,
};

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("bind error: {0}")]
    Bind(#[from] std::io::Error),

    #[error("accept error: {0}")]
    Accept(String),

    #[error("server error: {0}")]
    Server(String),
}

#[cfg(test)]
mod tests;
