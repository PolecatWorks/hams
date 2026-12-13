#![warn(missing_docs)]

//! Provide a FFI interface to health utility funcitons

pub mod error;
pub mod hams;
mod preflight;
/// This module provides the health probes
pub mod probe;
mod tokio_tools;

use crate::probe::ffitraits::HealthProbe;

/// Health checks
use crate::probe::{AsyncHealthProbe, FFIProbe};

use self::hams::Hams;
use error::{FFIEnum, HamsError};
use ffi_helpers::catch_panic;
use ffi_log2::{LogParam, logger_init};
use hams::config::{HamsConfig, TaskConfig};
use libc::c_void;
use log::{error, info};
use probe::ffitraits::BoxedHealthProbe;
use probe::kick::Kick;
use probe::manual::Manual;

use std::ffi::{CStr, CString};
use std::panic::AssertUnwindSafe;
use std::process;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Name of the Crate
const NAME: &str = env!("CARGO_PKG_NAME");
/// Version of the Crate
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Return the version of the library
#[unsafe(no_mangle)]
pub extern "C" fn hams_version() -> *mut libc::c_char {
    let version = format!("{NAME}:{VERSION}");
    let c_version = std::ffi::CString::new(version).unwrap();
    c_version.into_raw()
}

/// Free the string returned by hams_version
///
/// # Safety
/// This function must be called with a pointer returned by hams_version
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_version_free(ptr: *mut libc::c_char) {
    if !ptr.is_null() {
        unsafe { drop(CString::from_raw(ptr)) };
    }
}

/// Return the byte length (including trailing NUL) of the last FFI error message
/// on the calling thread, or `0` if no error is recorded.
#[unsafe(no_mangle)]
pub extern "C" fn hams_last_error_length() -> libc::c_int {
    ffi_helpers::error_handling::last_error_length()
}

/// Copy the last FFI error message on the calling thread into `buffer` as UTF-8.
///
/// Returns the number of bytes written (including trailing NUL), `0` if no error
/// is recorded, or `-1` if `buffer` is null or `length` is too small.
///
/// # Safety
/// `buffer` must point to a writable buffer of at least `length` bytes (or be null).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_last_error_message(
    buffer: *mut libc::c_char,
    length: libc::c_int,
) -> libc::c_int {
    if buffer.is_null() || length <= 0 {
        return -1;
    }
    unsafe { ffi_helpers::error_handling::error_message_utf8(buffer, length) }
}

/// Clear the last FFI error message on the calling thread.
#[unsafe(no_mangle)]
pub extern "C" fn hams_clear_last_error() {
    ffi_helpers::error_handling::clear_last_error();
}

#[cfg_attr(doc, aquamarine::aquamarine)]
///
/// Register logging for uservice
/// ```mermaid
/// sequenceDiagram
///     participant Main
///     participant UService
///     participant Sample01
///
///     rect rgba(50,50,255,0.1)
///     note right of Main: Main register library and SoService
///
///     Main->>+UService: so_library_register
///     UService->>-Main: (SoLibrary)
///
///     Main->>+UService: so_service_register_ffi(SoLibrary)
///     UService->>-Main: (SoService)
///     end
/// ```
///
/// Initialise the FFI based logging for this crate
#[unsafe(no_mangle)]
pub extern "C" fn hams_logger_init(param: LogParam) -> i32 {
    // ffi_helpers::null_pointer_check!(param);
    catch_panic!(
        unsafe { logger_init(param) };
        info!(
            "Logging registered for {}:{} (PID: {})",
            NAME,
            VERSION,
            process::id()
        );
        Ok(1)
    )
}

/// # Safety
///
/// Initialise the hams object giving it a name on construction
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_new(
    name: *const libc::c_char,
    version: *const libc::c_char,
    address: *const libc::c_char,
    logging: bool,
) -> *mut Hams {
    ffi_helpers::null_pointer_check!(name);
    ffi_helpers::null_pointer_check!(version);
    ffi_helpers::null_pointer_check!(address);

    catch_panic!(
        let name_str =  unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;

        let version_str =  unsafe { CStr::from_ptr(version) }
            .to_str()
            .map_err(HamsError::from)?;

        let address_str =  unsafe { CStr::from_ptr(address) }
            .to_str()
            .map_err(HamsError::from)?;

        let config = HamsConfig{
            name: name_str.to_string(),
            version: version_str.to_string(),
            address: address_str.parse()?,
            logging,
         };

        info!("Registering HaMS: {}", name_str);
        Ok(Box::into_raw(Box::new(Hams::new(config))))
    )
}

/// # Safety
///
/// Free the HaMS. The object must be created with `hams_new`
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_free(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let mut hams = AssertUnwindSafe(unsafe { Box::from_raw(ptr) });

    catch_panic!(
        let name = hams.name.clone();
        if hams.bound_port().is_some() {
            let _ = hams.stop();
        }
        info!("Releasing hams: {}", name);
        drop(hams);
        Ok(1)
    )
}

/// # Safety
/// Register the prometheus callback
/// This will register the prometheus callback with the HaMS object
/// ```rust
/// let x = 3;
/// assert_eq!(x, 3);
///
/// ```
/// # Safety
///
/// Register the prometheus callback
/// This will register the prometheus callback with the HaMS object
/// ```rust
/// use libc;
/// use hams::{hams_new,hams_register_prometheus};
///
/// // Define the callback function
/// extern "C" fn prometheus_callback(state: *const libc::c_void) -> *mut libc::c_char {
///       let prometheus = String::from("test");
///       let c_str_prometheus = std::ffi::CString::new(prometheus).unwrap();
///       c_str_prometheus.into_raw()
/// }
///
/// // Define the callback function to free the allocated memory
/// extern "C" fn prometheus_callback_free(ptr: *mut libc::c_char) {
///     unsafe {
///         if !ptr.is_null() {
///             std::ffi::CString::from_raw(ptr);
///         }
///     }
/// }
///
/// // Create a HaMS object
/// let name = std::ffi::CString::new("MyHaMS").unwrap();
/// let version = std::ffi::CString::new("0.0.1").unwrap();
/// let address = std::ffi::CString::new("127.0.0.1:0").unwrap();
/// let hams = unsafe { hams_new(name.as_ptr(), version.as_ptr(), address.as_ptr(), true) };
///
/// // Register the prometheus callback
/// let result = unsafe {
///     hams_register_prometheus(
///         hams,
///         prometheus_callback,
///         prometheus_callback_free,
///         std::ptr::null()
///     )
/// };
///
/// assert_eq!(result, 1);
/// ```
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_register_prometheus(
    ptr: *mut Hams,
    my_cb: extern "C" fn(ptr: *const c_void) -> *mut libc::c_char,
    my_cb_free: extern "C" fn(*mut libc::c_char),
    state: *const c_void,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("Registering Prometheus callback for {}", hams.name);

    catch_panic!(
        AssertUnwindSafe(hams).register_prometheus(my_cb, my_cb_free, state).expect("Register prometheus callbacks");

        Ok(1)
    )

    // )
}

/// Degregister promethues from HaMS
///
/// https://stackoverflow.com/questions/65762689/how-can-assertunwindsafe-be-used-with-the-catchunwind-future suggests we need to use AssertUnwindSafe to allow the use of async inside the catch_panic
///
/// # Safety
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_deregister_prometheus(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("Deregistering Prometheus callback for {}", hams.name);

    catch_panic!(
        AssertUnwindSafe(hams).deregister_prometheus().expect("Deregister prometheus");
        Ok(1)
    )
}

/// Register a shutdown callback
/// # Safety
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_register_shutdown(
    ptr: *mut Hams,
    my_cb: extern "C" fn(ptr: *mut c_void),
    state: *mut c_void,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("Registering Shutdown callback for {}", hams.name);

    catch_panic!(
        AssertUnwindSafe(hams).register_shutdown(my_cb, state).expect("Register shutdown callbacks");
        Ok(FFIEnum::Success as i32)
    )
}

/// DeRegister a shutdown callback
/// # Safety
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_deregister_shutdown(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("Deregistering Shutdown callback for {}", hams.name);

    catch_panic!(
        AssertUnwindSafe(hams).deregister_shutdown().expect("Deregister shutdown");
        Ok(FFIEnum::Success as i32)
    )
}

/// # Safety
///
/// Start the HaMS service synchronously (preflights, startup tasks, and TCP bind complete before returning).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_start(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("start my ham {}", hams.name);
    catch_panic!(match AssertUnwindSafe(hams).start() {
        Ok(()) => Ok(FFIEnum::Success as i32),
        Err(HamsError::AlreadyRunning) => {
            ffi_helpers::update_last_error(HamsError::AlreadyRunning);
            Ok(FFIEnum::AlreadyRunning as i32)
        }
        Err(e) => Err(e.into()),
    })
}

/// # Safety
///
/// Transition a running HaMS instance into `Draining` (readiness returns 503, liveness remains active,
/// host shutdown callback fires at most once). Returns `1` on success or `-4` (`NotRunning`) if stopped.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_drain(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &*ptr });
    info!("Drain HaMS {}", hams.name);
    catch_panic!(match AssertUnwindSafe(hams).drain() {
        Ok(()) => Ok(FFIEnum::Success as i32),
        Err(HamsError::NotRunning) => {
            ffi_helpers::update_last_error(HamsError::NotRunning);
            Ok(FFIEnum::NotRunning as i32)
        }
        Err(e) => Err(e.into()),
    })
}

/// # Safety
///
/// Return `1` if HaMS is currently draining, `0` if not draining, or `-1` on null pointer / error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_is_draining(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr, -1);

    let hams = AssertUnwindSafe(unsafe { &*ptr });
    catch_panic!(Ok(if hams.is_draining() { 1 } else { 0 }))
}

/// # Safety
///
/// Return the bound TCP port (`1..=65535`) while running or draining, `0` when stopped/unbound,
/// or `-1` on null pointer / error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_bound_port(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr, -1);

    let hams = AssertUnwindSafe(unsafe { &*ptr });
    catch_panic!(Ok(hams.bound_port().map_or(0, i32::from)))
}

/// # Safety
///
/// Stop the HaMS service cleanly from either `Running` or `Draining`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_stop(ptr: *mut Hams) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    info!("Stop HaMS {}", hams.name);
    catch_panic!(match AssertUnwindSafe(hams).stop() {
        Ok(_) => {
            info!("HaMS stopped");
            Ok(FFIEnum::Success as i32)
        }
        Err(e) => {
            match e {
                HamsError::NotRunning => {
                    info!("HaMS already stopped");
                    ffi_helpers::update_last_error(e);
                    Ok(FFIEnum::NotRunning as i32)
                }
                _ => {
                    println!("Failed to stop HaMS: {}", e);
                    Err(e.into())
                }
            }
        }
    })
}

/// # Safety
/// Insert a health probe into the alive list of a HaMS object
/// This will take ownership of the probe and store it
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_alive_insert(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    catch_panic!(

        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut () ) };

        info!("Adding alive probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());

        // Convert a BoxedHealthProbe to a FFIProbe (which is a Box<dyn AsyncHealthProbe>) so we can store it
        let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;

        let retval_bool = if AssertUnwindSafe(hams).alive_insert(ffi_probe) {
            1
        } else {
            0
        };
        Ok(retval_bool)
    )
}

/// # Safety
/// Remove a health probe from the alive list of a HaMS object
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_alive_remove(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });

    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut () ) };

        info!("Removing alive probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());

        let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;
        match AssertUnwindSafe(hams).alive_remove(&ffi_probe) {
            true => Ok(1),
            false => Ok(0),
        }
        // drop ffi_probe will delete the probe from the heap
        // AND the alive_remove should have dropped the one from the list
    )
}

/// # Safety
/// Insert a health probe into the ready list of a HaMS object
/// This will NOT take ownership of the probe but will store a copy of it
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_ready_insert(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    catch_panic!(

          // Take ownership of the probe
          let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut () ) };

          info!("Adding alive probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());
          // Convert a BoxedHealthProbe to a FFIProbe (which is a Box<dyn AsyncHealthProbe>) so we can store it
          let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;

        if AssertUnwindSafe(hams).ready_insert(ffi_probe) {
            Ok(1)
        } else {
            Ok(0)
        }
    )
}

/// # Safety
/// Remove a health probe from the ready list of a HaMS object
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_ready_remove(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });

    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut () ) };

        info!("Removing alive probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());

        let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;
        match AssertUnwindSafe(hams).ready_remove(&ffi_probe) {
            true => Ok(1),
            false => Ok(0),
        }
        // drop ffi_probe will delete the probe from the heap
        // AND the alive_remove should have dropped the one from the list
    )
}

/// # Safety
/// Insert a health probe into the startup list of a HaMS object
/// This will NOT take ownership of the probe but will store a copy of it
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_startup_insert(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });
    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut ()) };

        info!(
            "Adding startup probe: {}",
            unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy()
        );

        // Convert a BoxedHealthProbe to a FFIProbe (which is a Box<dyn AsyncHealthProbe>) so we can store it
        let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;

        if AssertUnwindSafe(hams).startup_insert(ffi_probe) {
            Ok(1)
        } else {
            Ok(0)
        }
    )
}

/// # Safety
/// Remove a health probe from the startup list of a HaMS object
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_startup_remove(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });

    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut ()) };

        info!(
            "Removing startup probe: {}",
            unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy()
        );

        let ffi_probe = Box::new(FFIProbe::from(probe)) as Box<dyn AsyncHealthProbe>;
        match AssertUnwindSafe(hams).startup_remove(&ffi_probe) {
            true => Ok(1),
            false => Ok(0),
        }
    )
}

/// # Safety
/// Insert a task into the startup list
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_startup_task_insert(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
    retries: u32,
    sleep_ms: u64,
    timeout_ms: u64,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });

    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut ()) };

        info!(
            "Adding startup task: {}",
            unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy()
        );

        // Convert a BoxedHealthProbe to a FFIProbe (which is a Box<dyn AsyncHealthProbe>) so we can store it
        let ffi_probe = Arc::new(FFIProbe::from(probe)) as Arc<dyn AsyncHealthProbe>;

        let config = TaskConfig {
            retries,
            sleep_ms,
            timeout_ms,
        };

        AssertUnwindSafe(hams).startup_task_insert(ffi_probe, config);
        Ok(1)
    )
}

/// # Safety
/// Insert a task into the shutdown list
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_shutdown_task_insert(
    ptr: *mut Hams,
    probe: *mut BoxedHealthProbe<'static>,
    retries: u32,
    sleep_ms: u64,
    timeout_ms: u64,
) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);
    ffi_helpers::null_pointer_check!(probe);

    let hams = AssertUnwindSafe(unsafe { &mut *ptr });

    catch_panic!(
        // Take ownership of the probe
        let probe = unsafe { BoxedHealthProbe::from_raw(probe as *mut ()) };

        info!(
            "Adding shutdown task: {}",
            unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy()
        );

        let ffi_probe = Arc::new(FFIProbe::from(probe)) as Arc<dyn AsyncHealthProbe>;

        let config = TaskConfig {
            retries,
            sleep_ms,
            timeout_ms,
        };

        AssertUnwindSafe(hams).shutdown_task_insert(ffi_probe, config);
        Ok(1)
    )
}

/// # Safety
/// Check the alive probe to see if it is still alive
/// TODO: This will require to store the runtime and block on teh thred while we execute on the async runtime
// #[no_mangle]
// pub unsafe extern "C" fn hams_alive_check(ptr: *mut Hams) -> i32 {
//     ffi_helpers::null_pointer_check!(ptr, -1);

//     let now = Instant::now();
//     catch_panic!(
//         let hams = unsafe {&mut *ptr};

//         if hams.alive.check(now).await.valid {
//             Ok(1)
//         } else {
//             Ok(0)
//         }
//     )
// }

/// Return a manual health probe
///   We must return a ManualHealthProbe so that we can call set/enable etc. Later we box it for poly use
/// # Safety
/// Create a manual health probe
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_new(name: *const libc::c_char, check: bool) -> *mut Manual {
    ffi_helpers::null_pointer_check!(name);

    let name_str = unsafe { CStr::from_ptr(name).to_str().map_err(HamsError::from) };

    match name_str {
        Ok(name_str) => {
            info!("Creating ManualHealthProbe: {}", name_str);
            Box::into_raw(Box::new(Manual::new(name_str, check)))
        }
        Err(e) => {
            error!("Failed to create ManualHealthProbe");
            let _ = e.into_ffi_enum_with_update();
            std::ptr::null_mut()
        }
    }
}

/// Free Manual Health Probe
///
/// # Safety
/// Free the Manual Health Probe. The object must be created with HaMS library
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_free(ptr: *mut Manual) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { Box::from_raw(ptr) };

        info!("Releasing manual probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());
        drop(probe);
        Ok(1)
    )
}

/// Return a boxed health probe from the manual health probe
/// # Safety
/// Return a boxed health probe from the manual health probe
#[unsafe(no_mangle)]
// pub unsafe extern "C" fn probe_manual_boxed(ptr: *mut Manual) -> *mut () {
pub unsafe extern "C" fn probe_manual_boxed(ptr: *mut Manual) -> *mut BoxedHealthProbe<'static> {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let x = {
            let probe =  unsafe { (*ptr).clone() };
            let boxed_probe = BoxedHealthProbe::new(probe);


            // Use into_raw to pass ownership to the caller
            boxed_probe.into_raw() as *mut BoxedHealthProbe<'static>
        };

        Ok(x)
    )
}

/// Free Health Probe
/// # Safety
/// Free the Health Probe. The object must be created with HaMS library
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_free(ptr: *mut BoxedHealthProbe) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { BoxedHealthProbe::from_raw(ptr as *mut ()) };

        info!("Releasing probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());
        drop(probe);
        Ok(1)
    )
}

/// Enable the Manual Health Probe
/// # Safety
/// Enable the Manual Health Probe
/// This will set the check to true
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_enable(ptr: *mut Manual) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { &*ptr };
        probe.enable();
        Ok(1)
    )
}

/// Disable the Manual Health Probe
/// # Safety
/// Disable the Manual Health Probe
/// This will set the check to false
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_disable(ptr: *mut Manual) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { &*ptr };
        probe.disable();
        Ok(1)
    )
}

/// Toggle the Manual Health Probe
/// # Safety
/// Toggle the Manual Health Probe
/// This will set the check to the opposite of the current value
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_toggle(ptr: *mut Manual) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { &*ptr };
        probe.toggle();
        Ok(1)
    )
}

/// Check the Manual Health Probe
/// # Safety
/// Check the Manual Health Probe
/// This will return the current value of the check
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_manual_check(ptr: *mut Manual) -> i32 {
    ffi_helpers::null_pointer_check!(ptr, -1);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    catch_panic!(
        let probe = unsafe { &*ptr };

        Ok(probe.check(now.try_into()?) as i32)
    )
}

/// Return a kick health probe
///
/// # Safety
/// Create a kick health probe with a watchdog margin in milliseconds
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_kick_new(name: *const libc::c_char, margin_ms: u64) -> *mut Kick {
    ffi_helpers::null_pointer_check!(name);

    catch_panic!(
        let name_str = unsafe { CStr::from_ptr(name) }
            .to_str()
            .map_err(HamsError::from)?;
        let margin = std::time::Duration::from_millis(margin_ms);
        info!("Creating KickHealthProbe: {} ({}ms)", name_str, margin_ms);

        let probe = probe::kick::Kick::new(name_str, margin);
        Ok(Box::into_raw(Box::new(probe)))
    )
}

/// Free Health Probe
///
/// # Safety
/// Free the Health Probe. The object must be created with HaMS library
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_kick_free(ptr: *mut Kick) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { Box::from_raw(ptr) };

        // let name = &probe.name();

        // let name = CString::from_raw(probe.name());
        info!("Releasing kick probe: {}", unsafe { CStr::from_ptr(probe.name()) }.to_string_lossy());
        drop(probe);
        Ok(1)
    )
}

/// Call kick method
///
/// # Safety
/// Call the kick method on the Kick object
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_kick_kick(ptr: *mut Kick) -> i32 {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { &*ptr };
        probe.kick();
        Ok(1)
    )
}

/// Return a boxed health probe from the manual health probe
/// # Safety
/// Return a boxed health probe from the manual health probe
#[unsafe(no_mangle)]
pub unsafe extern "C" fn probe_kick_boxed(ptr: *mut Kick) -> *mut BoxedHealthProbe<'static> {
    ffi_helpers::null_pointer_check!(ptr);

    catch_panic!(
        let probe = unsafe { (*ptr).clone() };
        let boxed_probe = BoxedHealthProbe::new(probe);

        Ok(boxed_probe.into_raw() as *mut BoxedHealthProbe<'static>)
    )
}

/// Test the FFI interfaces
#[cfg(test)]
mod tests {

    use std::{ptr, thread, time::Duration};

    use ffi_log2::log_param;

    use crate::error::ffi_error_to_result;

    use super::*;

    #[ignore]
    #[test]
    fn logger_init() {
        let retval = hams_logger_init(log_param());

        assert_ne!(retval, 0);
    }

    /// Test the register_prometheus function
    /// This will register the prometheus callback with the HaMS object
    #[test]
    fn register_prometheus() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8079").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };
        assert_ne!(my_hams, ptr::null_mut());

        println!("initialised HaMS");

        // Define the callback function
        extern "C" fn prometheus_callback(ptr: *const c_void) -> *mut libc::c_char {
            let state = unsafe { &*(ptr as *const String) };

            let prometheus = format!("test {state}");
            let c_str_prometheus = std::ffi::CString::new(prometheus).unwrap();
            c_str_prometheus.into_raw()
        }

        // Define the callback function to free the allocated memory
        extern "C" fn prometheus_callback_free(ptr: *mut libc::c_char) {
            unsafe {
                if !ptr.is_null() {
                    drop(std::ffi::CString::from_raw(ptr));
                }
            }
        }

        let result = unsafe {
            hams_register_prometheus(
                my_hams,
                prometheus_callback,
                prometheus_callback_free,
                ptr::null(),
            )
        };
        assert_eq!(result, 1);

        let result = unsafe { hams_deregister_prometheus(my_hams) };
        assert_eq!(result, 1);

        let retval = unsafe { hams_free(my_hams) };

        assert_eq!(retval, 1);
    }

    #[test]
    fn hams_init_free() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8079").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_ne!(my_hams, ptr::null_mut());

        println!("initialised HaMS");

        let retval = unsafe { hams_free(my_hams) };

        assert_eq!(retval, 1);
    }

    #[test]
    fn null_init_name() {
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8079").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                ptr::null(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_eq!(my_hams, ptr::null_mut());

        assert!(ffi_error_to_result().is_err(), "Error should be returned");

        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );
    }

    #[test]
    fn null_init_address() {
        let c_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_name.as_ptr(),
                c_library_version.as_ptr(),
                ptr::null(),
                c_logging,
            )
        };

        assert_eq!(my_hams, ptr::null_mut());

        assert!(ffi_error_to_result().is_err(), "Error should be returned");

        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );
    }

    #[test]
    fn invalid_init_address() {
        let c_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("noaddress:noport").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_eq!(my_hams, ptr::null_mut());

        assert!(ffi_error_to_result().is_err(), "Error should be returned");

        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: invalid socket address syntax"
        );
    }

    #[test]
    fn null_free() {
        let retval = unsafe { hams_free(ptr::null_mut()) };

        assert_eq!(retval, 0);

        assert!(ffi_error_to_result().is_err(), "Error should be returned");
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );
    }

    // create and free manual probe
    #[test]
    fn probe_manual_create_free() {
        let my_probe = unsafe { probe_manual_new(ptr::null(), true) };
        assert_eq!(my_probe, ptr::null_mut());
        assert!(ffi_error_to_result().is_err(), "Error should be returned");
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );

        let c_probe_name = std::ffi::CString::new("name").unwrap();

        let my_probe = unsafe { probe_manual_new(c_probe_name.as_ptr(), true) };

        assert_ne!(my_probe, ptr::null_mut());

        println!("initialised Manual Probe");

        let retval = unsafe { probe_manual_free(my_probe) };

        assert_eq!(retval, 1);

        let retval = unsafe { probe_free(ptr::null_mut()) };
        assert_eq!(retval, 0);
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );
    }

    // Create and free kick probe
    #[test]
    fn probe_kick_create_free() {
        let my_probe = unsafe { probe_kick_new(ptr::null(), 10) };
        assert_eq!(my_probe, ptr::null_mut());
        assert!(ffi_error_to_result().is_err(), "Error should be returned");
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );

        let c_probe_name = std::ffi::CString::new("name").unwrap();

        let my_probe = unsafe { probe_kick_new(c_probe_name.as_ptr(), 10) };

        assert_ne!(my_probe, ptr::null_mut());

        println!("initialised Kick Probe");

        let retval = unsafe { probe_kick_free(my_probe) };

        assert_eq!(retval, 1);

        let retval = unsafe { probe_kick_free(ptr::null_mut()) };
        assert_eq!(retval, 0);
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: A null pointer was passed in where it wasn't expected"
        );
    }

    // Create Hams and insert + remove manual probe
    #[test]
    fn ffi_hams_start_stop() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8077").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_ne!(my_hams, ptr::null_mut());

        println!("initialised HaMS");

        let retval = unsafe { hams_start(my_hams) };
        thread::sleep(Duration::from_secs(1));

        assert_eq!(retval, 1);

        let retval = unsafe { hams_stop(my_hams) };

        assert_eq!(retval, FFIEnum::Success as i32);

        let retval = unsafe { hams_stop(my_hams) };
        assert_eq!(retval, FFIEnum::NotRunning as i32);
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: Service is not running"
        );

        let retval = unsafe { hams_free(my_hams) };

        assert_eq!(retval, 1);
    }

    // Test when we start HaMS and the port is already in use
    #[test]
    fn ffi_hams_start_port_in_use() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8078").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_ne!(my_hams, ptr::null_mut());

        let retval = unsafe { hams_start(my_hams) };
        thread::sleep(Duration::from_secs(1));

        assert_eq!(retval, 1);

        let my_hams2 = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        assert_ne!(my_hams2, ptr::null_mut());

        let retval = unsafe { hams_start(my_hams) };
        assert_eq!(retval, FFIEnum::AlreadyRunning as i32);

        assert!(ffi_error_to_result().is_err(), "Error should be returned");
        assert_eq!(
            ffi_error_to_result().err().unwrap().to_string(),
            "FFI Error: Service is already running and cannot be started again"
        );
        let retval = unsafe { hams_free(my_hams2) };
        assert_eq!(retval, 1);

        let retval = unsafe { hams_stop(my_hams) };
        assert_eq!(retval, 1);

        let retval = unsafe { hams_free(my_hams) };

        assert_eq!(retval, 1);
    }

    // Test insert remove of manual probe into hams
    #[test]
    fn hams_insert_remove_manual() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8079").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };
        assert_ne!(my_hams, ptr::null_mut());

        println!("initialised HaMS");

        let c_probe_name = std::ffi::CString::new("name").unwrap();

        let my_probe = unsafe { probe_manual_new(c_probe_name.as_ptr(), true) };
        assert_ne!(my_probe, ptr::null_mut());

        // let check_response = unsafe { hams_alive_check(my_hams) };
        // assert_eq!(check_response, 1);

        let probe_boxed = unsafe { probe_manual_boxed(my_probe) };
        assert_ne!(probe_boxed, ptr::null_mut());

        let retval = unsafe { hams_alive_insert(my_hams, probe_boxed) };
        assert_eq!(retval, 1);

        // let check_response = unsafe { hams_alive_check(my_hams) };
        // assert_eq!(check_response, 1);

        let probe_boxed = unsafe { probe_manual_boxed(my_probe) };
        assert_ne!(probe_boxed, ptr::null_mut());

        let retval = unsafe { hams_alive_remove(my_hams, probe_boxed) };
        assert_eq!(retval, 1);

        // let check_response = unsafe { hams_alive_check(my_hams) };
        // assert_eq!(check_response, 1);

        let retval = unsafe { probe_manual_free(my_probe) };
        assert_eq!(retval, 1);

        let retval = unsafe { hams_free(my_hams) };
        assert_eq!(retval, 1);
    }

    // Test of register deregister shutdown with state
    #[test]
    fn hams_register_deregister_shutdown() {
        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8076").unwrap();
        let c_logging = true;

        let state = 0;
        extern "C" fn shutdown_callback(state: *mut c_void) {
            let state = unsafe { &mut *(state as *mut i32) };
            *state += 1;
        }

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        let retval = unsafe {
            hams_register_shutdown(
                my_hams,
                shutdown_callback,
                &state as *const i32 as *mut c_void,
            )
        };
        assert_eq!(retval, FFIEnum::Success as i32);

        unsafe { hams_start(my_hams) };

        assert!(state == 0);

        unsafe { hams_stop(my_hams) };
        assert!(state == 1);

        let retval = unsafe { hams_deregister_shutdown(my_hams) };
        assert_eq!(retval, FFIEnum::Success as i32);
    }

    // Test startup task insert
    #[test]
    fn test_startup_task_insert() {
        use crate::probe::http::{probe_http_boxed, probe_http_free, probe_http_new};

        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8075").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        let c_probe_name = std::ffi::CString::new("http_probe").unwrap();
        let c_url = std::ffi::CString::new("http://example.com").unwrap();
        let http_probe =
            unsafe { probe_http_new(c_probe_name.as_ptr(), c_url.as_ptr(), std::ptr::null(), 0) };

        // probe_http_boxed returns a new BoxedHealthProbe (cloned internally)
        let boxed_probe = unsafe { probe_http_boxed(http_probe) };

        let retval = unsafe { hams_startup_task_insert(my_hams, boxed_probe, 3, 100, 1000) };
        assert_eq!(retval, 1);

        unsafe { probe_http_free(http_probe) };
        unsafe { hams_free(my_hams) };
    }

    // Test shutdown task insert
    #[test]
    fn test_shutdown_task_insert() {
        use crate::probe::http::{probe_http_boxed, probe_http_free, probe_http_new};

        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8073").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        let c_probe_name = std::ffi::CString::new("http_probe_shutdown").unwrap();
        let c_url = std::ffi::CString::new("http://example.com").unwrap();
        let http_probe =
            unsafe { probe_http_new(c_probe_name.as_ptr(), c_url.as_ptr(), std::ptr::null(), 0) };

        // probe_http_boxed returns a new BoxedHealthProbe (cloned internally)
        let boxed_probe = unsafe { probe_http_boxed(http_probe) };

        let retval = unsafe { hams_shutdown_task_insert(my_hams, boxed_probe, 3, 100, 1000) };
        assert_eq!(retval, 1);

        unsafe { probe_http_free(http_probe) };
        unsafe { hams_free(my_hams) };
    }

    // Test inserting HTTP probe into alive check to ensure it doesn't panic on async runtime
    #[test]
    fn test_http_probe_in_alive_check() {
        use crate::probe::http::{probe_http_boxed, probe_http_free, probe_http_new};

        let c_library_name = std::ffi::CString::new("name").unwrap();
        let c_library_version = std::ffi::CString::new("0.0.0").unwrap();
        let c_address = std::ffi::CString::new("0.0.0.0:8074").unwrap();
        let c_logging = true;

        let my_hams = unsafe {
            hams_new(
                c_library_name.as_ptr(),
                c_library_version.as_ptr(),
                c_address.as_ptr(),
                c_logging,
            )
        };

        let c_probe_name = std::ffi::CString::new("http_alive_probe").unwrap();
        // Use a URL that will likely fail or succeed but shouldn't panic.
        // We just want to check runtime compatibility.
        let c_url = std::ffi::CString::new("http://example.com").unwrap();
        let http_probe =
            unsafe { probe_http_new(c_probe_name.as_ptr(), c_url.as_ptr(), std::ptr::null(), 0) };

        let boxed_probe = unsafe { probe_http_boxed(http_probe) };

        let retval = unsafe { hams_alive_insert(my_hams, boxed_probe) };
        assert_eq!(retval, 1);

        // Start Hams (this starts the tokio runtime)
        let retval = unsafe { hams_start(my_hams) };
        assert_eq!(retval, 1);

        // Let it run for a bit to trigger the check
        thread::sleep(Duration::from_millis(500));

        unsafe { hams_stop(my_hams) };
        unsafe { probe_http_free(http_probe) };
        unsafe { hams_free(my_hams) };
    }

    #[test]
    fn probe_free_releases_boxed_probes() {
        use crate::probe::dns::{probe_dns_boxed, probe_dns_free, probe_dns_new};
        use crate::probe::http::{probe_http_boxed, probe_http_free, probe_http_new};
        use crate::probe::tcp::{probe_tcp_boxed, probe_tcp_free, probe_tcp_new};

        let c_name = std::ffi::CString::new("boxed_free_test").unwrap();
        let manual = unsafe { probe_manual_new(c_name.as_ptr(), true) };
        assert!(!manual.is_null());
        let manual_boxed = unsafe { probe_manual_boxed(manual) };
        assert!(!manual_boxed.is_null());
        assert_eq!(unsafe { probe_free(manual_boxed) }, 1);
        assert_eq!(unsafe { probe_manual_free(manual) }, 1);

        let kick = unsafe { probe_kick_new(c_name.as_ptr(), 5000) };
        assert!(!kick.is_null());
        let kick_boxed = unsafe { probe_kick_boxed(kick) };
        assert!(!kick_boxed.is_null());
        assert_eq!(unsafe { probe_free(kick_boxed) }, 1);
        assert_eq!(unsafe { probe_kick_free(kick) }, 1);

        let c_url = std::ffi::CString::new("http://example.com").unwrap();
        let http = unsafe { probe_http_new(c_name.as_ptr(), c_url.as_ptr(), ptr::null(), 0) };
        assert!(!http.is_null());
        let http_boxed = unsafe { probe_http_boxed(http) };
        assert!(!http_boxed.is_null());
        assert_eq!(unsafe { probe_free(http_boxed) }, 1);
        assert_eq!(unsafe { probe_http_free(http) }, 1);

        let c_host = std::ffi::CString::new("localhost").unwrap();
        let dns = unsafe { probe_dns_new(c_name.as_ptr(), c_host.as_ptr()) };
        assert!(!dns.is_null());
        let dns_boxed = unsafe { probe_dns_boxed(dns) };
        assert!(!dns_boxed.is_null());
        assert_eq!(unsafe { probe_free(dns_boxed) }, 1);
        assert_eq!(unsafe { probe_dns_free(dns) }, 1);

        let c_addr = std::ffi::CString::new("127.0.0.1:80").unwrap();
        let tcp = unsafe { probe_tcp_new(c_name.as_ptr(), c_addr.as_ptr(), 100) };
        assert!(!tcp.is_null());
        let tcp_boxed = unsafe { probe_tcp_boxed(tcp) };
        assert!(!tcp_boxed.is_null());
        assert_eq!(unsafe { probe_free(tcp_boxed) }, 1);
        assert_eq!(unsafe { probe_tcp_free(tcp) }, 1);
    }

    #[test]
    fn probe_manual_new_invalid_utf8_returns_null() {
        ffi_helpers::error_handling::clear_last_error();
        let bad_utf8: [u8; 3] = [0xff, 0xfe, 0x00];
        let ptr = unsafe { probe_manual_new(bad_utf8.as_ptr() as *const libc::c_char, true) };
        assert_eq!(ptr, ptr::null_mut());
        assert!(ffi_error_to_result().is_err());
    }

    #[test]
    fn probe_kick_new_subsecond_margin_ms() {
        let c_name = std::ffi::CString::new("subsec_kick").unwrap();
        let ptr = unsafe { probe_kick_new(c_name.as_ptr(), 150) };
        assert!(!ptr.is_null());

        let probe = unsafe { &*ptr };
        assert_eq!(probe.check(0), 1);

        thread::sleep(Duration::from_millis(250));
        assert_eq!(probe.check(0), 0);

        assert_eq!(unsafe { probe_kick_kick(ptr) }, 1);
        assert_eq!(probe.check(0), 1);

        assert_eq!(unsafe { probe_kick_free(ptr) }, 1);
    }

    #[test]
    fn probe_kick_new_invalid_utf8_returns_null() {
        ffi_helpers::error_handling::clear_last_error();
        let bad_utf8: [u8; 3] = [0xff, 0xfe, 0x00];
        let ptr = unsafe { probe_kick_new(bad_utf8.as_ptr() as *const libc::c_char, 1000) };
        assert_eq!(ptr, ptr::null_mut());
        assert!(ffi_error_to_result().is_err());
    }

    #[test]
    fn hams_version_roundtrip() {
        let ver_ptr = hams_version();
        assert!(!ver_ptr.is_null());
        let ver = unsafe { CStr::from_ptr(ver_ptr.cast_const()) }
            .to_str()
            .unwrap();
        assert!(ver.starts_with("hams:"));
        unsafe { hams_version_free(ver_ptr) };
    }

    #[test]
    fn hams_last_error_c_api_roundtrip() {
        hams_clear_last_error();
        assert_eq!(hams_last_error_length(), 0);

        let c_name = std::ffi::CString::new("err_test").unwrap();
        let c_version = std::ffi::CString::new("0.1.0").unwrap();
        let c_addr = std::ffi::CString::new("not_an_addr").unwrap();
        let ptr = unsafe { hams_new(c_name.as_ptr(), c_version.as_ptr(), c_addr.as_ptr(), false) };
        assert!(ptr.is_null());

        let len = hams_last_error_length();
        assert!(len > 1, "Expected non-empty last error length, got {len}");

        // Null buffer and undersized buffer must return -1
        assert_eq!(unsafe { hams_last_error_message(ptr::null_mut(), len) }, -1);
        let mut tiny = [0 as libc::c_char; 1];
        assert_eq!(unsafe { hams_last_error_message(tiny.as_mut_ptr(), 1) }, -1);

        let mut buf = vec![0u8; len as usize];
        let written =
            unsafe { hams_last_error_message(buf.as_mut_ptr() as *mut libc::c_char, len) };
        assert_eq!(written, len);
        let msg = CStr::from_bytes_with_nul(&buf[..written as usize])
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            msg.contains("socket address"),
            "Unexpected error message: {msg}"
        );

        hams_clear_last_error();
        assert_eq!(hams_last_error_length(), 0);
    }

    #[test]
    fn probe_http_new_invalid_url_sets_last_error() {
        use crate::probe::http::probe_http_new;

        hams_clear_last_error();
        let c_name = std::ffi::CString::new("bad_http").unwrap();
        let c_url = std::ffi::CString::new("not a url").unwrap();
        let ptr = unsafe { probe_http_new(c_name.as_ptr(), c_url.as_ptr(), ptr::null(), 0) };
        assert!(ptr.is_null());
        assert!(hams_last_error_length() > 0);
        let err = ffi_error_to_result().unwrap_err().to_string();
        assert!(err.contains("Invalid URL"), "Unexpected error: {err}");
    }

    #[test]
    fn probe_tcp_new_invalid_addr_sets_last_error() {
        use crate::probe::tcp::probe_tcp_new;

        hams_clear_last_error();
        let c_name = std::ffi::CString::new("bad_tcp").unwrap();
        let c_addr = std::ffi::CString::new("not_a_host_or_port").unwrap();
        let ptr = unsafe { probe_tcp_new(c_name.as_ptr(), c_addr.as_ptr(), 100) };
        assert!(ptr.is_null());
        assert!(hams_last_error_length() > 0);
        let err = ffi_error_to_result().unwrap_err().to_string();
        assert!(err.contains("Invalid address"), "Unexpected error: {err}");
    }
}
