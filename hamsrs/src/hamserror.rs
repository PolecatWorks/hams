use std::ffi::NulError;
use thiserror::Error;

use crate::hams::config::HamsConfigBuilderError;

#[repr(C)]
pub enum FFIEnum {
    /// No Error
    Success = 1,
    /// Null error
    NullError = 0,
    /// Unknown error
    UnknownError = -1,
    /// CString error
    CStringError = -2,
    /// AlreadyRunning error
    AlreadyRunning = -3,
    /// NotRunning error
    NotRunning = -4,
}

// Error type for handling errors on FFI calls
#[derive(Error, Debug)]
pub enum HamsError {
    /// A standard error with configurable message
    #[error("Generic error message (use sparigly): `{0}`")]
    Message(String),
    /// A Nul was found on FFI pointer
    #[error("NulError from FFI pointer")]
    NulError(#[from] NulError),

    /// Error when building config
    #[error("Error building config")]
    ConfigError(#[from] HamsConfigBuilderError),

    /// Service is already running
    #[error("Service is already running")]
    AlreadyRunning,
    /// Service is not running
    #[error("Service is not running")]
    NotRunning,
    /// Error message forwarded from the `libhams` C-API thread-local last-error store
    #[error("FFI Error: {0}")]
    FfiError(String),
    /// Internal mutex lock was poisoned
    #[error("Mutex lock poisoned")]
    PoisonError,

    /// An error with unknown source
    #[error("Unknown error")]
    Unknown,
    /// Try conversion from int
    #[error("Try conversion from int")]
    TryFromIntError(#[from] std::num::TryFromIntError),
}

/// Retrieve and clear the thread-local last error recorded inside `libhams`.
///
/// Returns `HamsError::FfiError(msg)` if a diagnostic message is present, or falls
/// back to `HamsError::Message(fallback)` when the C-API call returned a non-error
/// falsy status (such as duplicate probe insertion).
pub(crate) fn last_ffi_error(fallback: impl Into<String>) -> HamsError {
    let err_len = unsafe { crate::ffi::hams_last_error_length() };
    if err_len <= 0 {
        return HamsError::Message(fallback.into());
    }

    let mut buffer = vec![0u8; err_len as usize];
    let bytes_written = unsafe {
        crate::ffi::hams_last_error_message(buffer.as_mut_ptr() as *mut libc::c_char, err_len)
    };
    unsafe { crate::ffi::hams_clear_last_error() };

    if bytes_written > 0 {
        let content_len = (bytes_written as usize).saturating_sub(1);
        buffer.truncate(content_len);
        let msg = String::from_utf8_lossy(&buffer).into_owned();
        if !msg.is_empty() {
            return HamsError::FfiError(msg);
        }
    }

    HamsError::Message(fallback.into())
}

// impl fmt::Display for HamsError {
//     fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
//         match self {
//             HamsError::Message(msg) => write!(f, "Custom error: {}", msg),
//             HamsError::NulError => write!(f, "Null was retuned"),
//             HamsError::TryFromIntError => write!(f, "Try conversion from int"),
//             HamsError::Unknown => todo!(),
//         }
//     }
// }

// impl Error for HamsError {}

// impl From<NulError> for HamsError {
//     fn from(_: NulError) -> HamsError {
//         HamsError::NulError
//     }
// }
