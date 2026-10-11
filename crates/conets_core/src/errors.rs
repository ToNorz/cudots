use thiserror::Error;

#[derive(Error, Debug)]
pub enum ConetsError {
    #[error("Configuration error: {0}")]
    ConfigError(String),
    #[error("Provider error: {0}")]
    ProviderError(String),
    #[error("Tool execution error: {0}")]
    ToolError(String),
    #[error("I/O error: {0}")]
    IoError(#[from] std::io::Error),
}
