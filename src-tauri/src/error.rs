use serde::Serialize;

/// The error every command returns. The frontend shows `message`.
#[derive(Debug, thiserror::Error, Serialize, specta::Type)]
#[error("{message}")]
pub struct CommandError {
    pub message: String,
}

impl From<std::io::Error> for CommandError {
    fn from(e: std::io::Error) -> Self {
        CommandError {
            message: e.to_string(),
        }
    }
}

impl From<tauri::Error> for CommandError {
    fn from(e: tauri::Error) -> Self {
        CommandError {
            message: e.to_string(),
        }
    }
}

pub type CmdResult<T> = Result<T, CommandError>;

pub fn fail<T>(message: impl Into<String>) -> CmdResult<T> {
    Err(CommandError {
        message: message.into(),
    })
}
