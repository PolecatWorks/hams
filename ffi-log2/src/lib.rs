#![warn(missing_docs)]
// Examples from here: https://github.com/rust-lang/log/issues/421
//     and here: https://github.com/ratijas/rustc-issues/tree/dynlog-works
//! Work out what needs to be configured inside the DLL to enable the log forwarding.
//! Create a ffi function that enables the logging in the DLL to be configured (safely).
//! Creates function in the main that allows creating of the object that is used to configure the DLL funciton.

use log::{Level, LevelFilter, Log, Metadata, Record, RecordBuilder};
use std::{fmt, mem::ManuallyDrop, sync::OnceLock};

/// FFI-safe borrowed Rust &str. Can represents `Option<&str>` by setting ptr to null.
#[repr(C)]
pub struct RustStr {
    /// pointer to c-FFI safe string chars
    pub ptr: *const u8,
    /// length of rust string for C
    pub len: usize,
}
/** Convert to RustStr from str */
impl<'a> From<&'a str> for RustStr {
    fn from(s: &'a str) -> Self {
        let bytes = s.as_bytes();
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len(),
        }
    }
}
impl<'a> From<Option<&'a str>> for RustStr {
    fn from(o: Option<&'a str>) -> Self {
        match o {
            None => Self {
                ptr: std::ptr::null(),
                len: 0,
            },
            Some(s) => Self::from(s),
        }
    }
}

impl RustStr {
    /// # Safety
    ///
    /// Convert RustStr to str. Care must be taken to check and validate across FFI boundaries
    pub unsafe fn to_str<'a>(&self) -> &'a str {
        let bytes = std::slice::from_raw_parts(self.ptr, self.len);
        std::str::from_utf8_unchecked(bytes)
    }
    /// # Safety
    ///
    /// Convert to Optional RustStr. Use null to reference as None
    pub unsafe fn to_opt_str<'a>(&self) -> Option<&'a str> {
        if self.ptr.is_null() {
            None
        } else {
            Some(self.to_str())
        }
    }
}

/// Provide an enum class for describing the type of logging to use
#[repr(usize)]
#[derive(Copy, Debug, Hash, PartialEq, Eq)]
pub enum ExternCLevel {
    /// The "error" level.
    ///
    /// Designates very serious errors.
    // This way these line up with the discriminants for LevelFilter below
    // This works because Rust treats field-less enums the same way as C does:
    // https://doc.rust-lang.org/reference/items/enumerations.html#custom-discriminant-values-for-field-less-enumerations
    Error = 1,
    /// The "warn" level.
    ///
    /// Designates hazardous situations.
    Warn,
    /// The "info" level.
    ///
    /// Designates useful information.
    Info,
    /// The "debug" level.
    ///
    /// Designates lower priority information.
    Debug,
    /// The "trace" level.
    ///
    /// Designates very low priority, often extremely verbose, information.
    Trace,
}

impl From<Level> for ExternCLevel {
    // From Level (Rust) to ExternCLevel (FFI)
    fn from(level: Level) -> Self {
        match level {
            Level::Error => ExternCLevel::Error,
            Level::Warn => ExternCLevel::Warn,
            Level::Info => ExternCLevel::Info,
            Level::Debug => ExternCLevel::Debug,
            Level::Trace => ExternCLevel::Trace,
        }
    }
}
impl From<ExternCLevel> for Level {
    // From ExternCLevel (FFI) to Level (Rust)
    fn from(val: ExternCLevel) -> Self {
        match val {
            ExternCLevel::Error => Level::Error,
            ExternCLevel::Warn => Level::Warn,
            ExternCLevel::Info => Level::Info,
            ExternCLevel::Debug => Level::Debug,
            ExternCLevel::Trace => Level::Trace,
        }
    }
}
impl Clone for ExternCLevel {
    #[inline]
    fn clone(&self) -> ExternCLevel {
        *self
    }
}

#[repr(usize)]
#[derive(Copy, Debug, Hash, PartialEq, Eq)]
/// Describe the filtering level to apply
pub enum ExternCLevelFilter {
    /// A level lower than all log levels.
    Off,
    /// Corresponds to the `Error` log level.
    Error,
    /// Corresponds to the `Warn` log level.
    Warn,
    /// Corresponds to the `Info` log level.
    Info,
    /// Corresponds to the `Debug` log level.
    Debug,
    /// Corresponds to the `Trace` log level.
    Trace,
}

impl From<LevelFilter> for ExternCLevelFilter {
    // From LevelFilter (Rust) to ExternCLevelFilter (FFI)
    fn from(filter: LevelFilter) -> Self {
        match filter {
            LevelFilter::Off => ExternCLevelFilter::Off,
            LevelFilter::Error => ExternCLevelFilter::Error,
            LevelFilter::Warn => ExternCLevelFilter::Warn,
            LevelFilter::Info => ExternCLevelFilter::Info,
            LevelFilter::Debug => ExternCLevelFilter::Debug,
            LevelFilter::Trace => ExternCLevelFilter::Trace,
        }
    }
}
impl From<ExternCLevelFilter> for LevelFilter {
    // From ExternCLevelFilter (FFI) to LevelFilter (Rust)
    fn from(val: ExternCLevelFilter) -> Self {
        match val {
            ExternCLevelFilter::Off => LevelFilter::Off,
            ExternCLevelFilter::Error => LevelFilter::Error,
            ExternCLevelFilter::Warn => LevelFilter::Warn,
            ExternCLevelFilter::Info => LevelFilter::Info,
            ExternCLevelFilter::Debug => LevelFilter::Debug,
            ExternCLevelFilter::Trace => LevelFilter::Trace,
        }
    }
}
impl Clone for ExternCLevelFilter {
    #[inline]
    fn clone(&self) -> ExternCLevelFilter {
        *self
    }
}

/// FFI-safe Metadata
#[repr(C)]
pub struct ExternCMetadata {
    /// Log verbosity
    pub level: ExternCLevel,
    /// Log target
    pub target: RustStr,
}

impl ExternCMetadata {
    /// # Safety
    ///
    /// convert to metadata for use in log functions. Convert from FFI to Metadata
    pub unsafe fn as_metadata(&self) -> Metadata<'_> {
        let level = self.level;
        let target = self.target.to_str();
        Metadata::builder()
            .level(level.into())
            .target(target)
            .build()
    }
}

impl<'a> From<&Metadata<'a>> for ExternCMetadata {
    fn from(m: &Metadata<'a>) -> Self {
        Self {
            level: m.level().into(),
            target: m.target().into(),
        }
    }
}

/// FFI-safe owned Rust String.
#[repr(C)]
pub struct RustString {
    /// pointer to characters
    pub ptr: *mut u8,
    /// capacity
    pub cap: usize,
    /// length
    pub len: usize,
}
impl RustString {
    /// # Safety
    ///
    /// covert to String from FFI version
    pub unsafe fn to_str<'a>(&self) -> &'a str {
        RustStr {
            ptr: self.ptr as _,
            len: self.len,
        }
        .to_str()
    }
    /// # Safety
    ///
    /// Convert to Optional String from FFI version
    pub unsafe fn into_string(self) -> String {
        String::from_raw_parts(self.ptr, self.len, self.cap)
    }
}

impl From<String> for RustString {
    fn from(s: String) -> Self {
        let mut me = ManuallyDrop::new(s);
        let (ptr, len, cap) = (me.as_mut_ptr(), me.len(), me.capacity());
        Self { ptr, len, cap }
    }
}
impl Drop for RustString {
    fn drop(&mut self) {
        unsafe {
            String::from_raw_parts(self.ptr, self.len, self.cap);
        }
    }
}

/// FFI-safe Record
#[repr(C)]
pub struct ExternCRecord {
    /// Extern C Metadata
    pub metadata: ExternCMetadata,
    /// fmt::Arguments<'a> are not FFI-safe, so we have no option but to format them beforehand.
    pub message: RustString,
    /// module path RustStr
    pub module_path: RustStr, // None points to null
    /// file name RustStr
    pub file: RustStr, // None points to null
    /// Line number of log entry
    pub line: i64, // None maps to -1, everything else should fit in u32.
}

impl<'a> From<&Record<'a>> for ExternCRecord {
    fn from(r: &Record<'a>) -> Self {
        let msg = r.args().to_string();
        Self {
            metadata: ExternCMetadata::from(r.metadata()),
            message: RustString::from(msg),
            module_path: RustStr::from(r.module_path()),
            file: RustStr::from(r.file()),
            line: r.line().map(|u| u as i64).unwrap_or(-1_i64),
        }
    }
}

impl ExternCRecord {
    /// # Safety
    ///
    /// Return the record build for the externCRecord
    pub unsafe fn as_record_builder(&self) -> RecordBuilder<'_> {
        let mut builder = Record::builder();
        builder
            // .args(self.message.to_str())
            // .args(format_args!("{}", "self.message.to_str()"))
            .metadata(self.metadata.as_metadata())
            .module_path(self.module_path.to_opt_str())
            .file(self.file.to_opt_str())
            .line(if self.line == -1 {
                None
            } else {
                Some(self.line as _)
            });
        builder
        // Return a Record here instead of a RecordBuilder
    }
}

/** LogParam is LogParam is a struct that transports the necessary objects to enable the configuration of the DLL logger.
 * This structure must be FFI-safe. It must be constructured into FFI safe structures from the original structures on the sending side and reconstruced into the log structures on the consume size of log functions.
 */
#[repr(C)]
pub struct LogParam {
    /// function to check if logging is enabled
    pub enabled: extern "C" fn(ExternCMetadata) -> bool,
    /// Write a log record
    pub log: extern "C" fn(&ExternCRecord),
    /// flush the logs
    pub flush: extern "C" fn(),
    /// value for the log level
    pub level: ExternCLevelFilter,
}

impl fmt::Debug for LogParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LogParam [{:p} {:p}]", self.enabled, self.flush)
        // f.debug_struct("LogParam")
        //  .field("enabled", &self.enabled)
        //  .finish()
    }
}

struct DLog;

static LOGPARAM: OnceLock<LogParam> = OnceLock::new();

/** init the DLL logging by passing in the references to the implemntation of the logging
 */
pub fn logger_init(param: LogParam) {
    let level = param.level;
    if LOGPARAM.set(param).is_err() {
        eprint!("log should only init once");
        return;
    }
    if let Err(err) = log::set_logger(&LOGGER).map(|_| log::set_max_level(level.into())) {
        eprint!("set logger failed:{}", err);
    }
}

fn param() -> &'static LogParam {
    LOGPARAM.get().expect("ffi-log2 logger not initialized")
}

/** Log implementation is the definition of the Interfaces used by the log library
 * This struct maps the Logging library API to the FFI provided objects for actual logging.
 */
impl Log for DLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        let metadata = ExternCMetadata::from(metadata);
        (param().enabled)(metadata)
    }

    fn log(&self, record: &Record) {
        let record = ExternCRecord::from(record);
        (param().log)(&record)
    }

    fn flush(&self) {
        (param().flush)()
    }
}

static LOGGER: DLog = DLog;

/// Create a CAPI function for the enabled function. This is used by the Dylib Log
///
/// This function is used in the main to create a CAPI function that can be transported
/// via LogParam to the SO logger initialisation funtions.
extern "C" fn enabled(meta: ExternCMetadata) -> bool {
    let metadata = unsafe { meta.as_metadata() };
    log::logger().enabled(&metadata)
}

/// Create a CAPI function for the log function. This is used by the Dylib Log
///
/// This function is used in the main to create a CAPI function that can be transported
/// via LogParam to the SO logger initialisation funtions.
extern "C" fn log(ext_record: &ExternCRecord) {
    let mut record_builder = unsafe { ext_record.as_record_builder() };
    let msg = unsafe { ext_record.message.to_str() };
    let args = format_args!("{msg}");
    let record = record_builder.args(args).build();
    log::logger().log(&record);
}

/// Create a CAPI function for the flush function. This is used by the Dylib Log
///
/// This function is used in the main to create a CAPI function that can be transported
/// via LogParam to the SO logger initialisation funtions.
extern "C" fn flush() {
    log::logger().flush()
}

/** extract the log parameters from the existing log implementation so that they can be shared to the DLL
 */
pub fn log_param() -> LogParam {
    LogParam {
        enabled,
        log,
        flush,
        level: log::max_level().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::{Level, LevelFilter};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FIRST_LOG_CALLS: AtomicUsize = AtomicUsize::new(0);
    static SECOND_LOG_CALLS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn first_enabled(_meta: ExternCMetadata) -> bool {
        true
    }

    extern "C" fn first_log(_record: &ExternCRecord) {
        FIRST_LOG_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn second_log(_record: &ExternCRecord) {
        SECOND_LOG_CALLS.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn noop_flush() {}

    #[test]
    fn test_level_conversion() {
        assert_eq!(ExternCLevel::from(Level::Error), ExternCLevel::Error);
        assert_eq!(ExternCLevel::from(Level::Warn), ExternCLevel::Warn);
        assert_eq!(ExternCLevel::from(Level::Info), ExternCLevel::Info);
        assert_eq!(ExternCLevel::from(Level::Debug), ExternCLevel::Debug);
        assert_eq!(ExternCLevel::from(Level::Trace), ExternCLevel::Trace);

        let level_error: Level = ExternCLevel::Error.into();
        assert_eq!(level_error, Level::Error);

        // Test round trip
        assert_eq!(
            Into::<Level>::into(ExternCLevel::from(Level::Warn)),
            Level::Warn
        );
    }

    #[test]
    fn test_level_filter_conversion() {
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Off),
            ExternCLevelFilter::Off
        );
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Error),
            ExternCLevelFilter::Error
        );
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Warn),
            ExternCLevelFilter::Warn
        );
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Info),
            ExternCLevelFilter::Info
        );
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Debug),
            ExternCLevelFilter::Debug
        );
        assert_eq!(
            ExternCLevelFilter::from(LevelFilter::Trace),
            ExternCLevelFilter::Trace
        );

        let filter_off: LevelFilter = ExternCLevelFilter::Off.into();
        assert_eq!(filter_off, LevelFilter::Off);

        // Test round trip
        assert_eq!(
            Into::<LevelFilter>::into(ExternCLevelFilter::from(LevelFilter::Debug)),
            LevelFilter::Debug
        );
    }

    #[test]
    fn test_logger_init_once_lock_is_idempotent() {
        logger_init(LogParam {
            enabled: first_enabled,
            log: first_log,
            flush: noop_flush,
            level: ExternCLevelFilter::Info,
        });
        logger_init(LogParam {
            enabled: first_enabled,
            log: second_log,
            flush: noop_flush,
            level: ExternCLevelFilter::Debug,
        });

        log::info!("once_lock_test");
        assert_eq!(FIRST_LOG_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(SECOND_LOG_CALLS.load(Ordering::SeqCst), 0);
    }
}
