use ffi_log2::LogParam;
use libc::c_void;

/// Opaque object representing HaMS objects.
/// Low level API access to the CAPI based on Rustonomican book (<https://doc.rust-lang.org/nomicon/ffi.html#representing-opaque-structs>)
/// This is a zero-sized type, which is a type that has no values. This type is used to represent the opaque object.
#[repr(C)]
pub struct Hams {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

/// Opaque object representing a type-erased boxed health probe in `libhams`.
#[repr(C)]
pub struct BoxedHealthProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

/// Opaque object representing HaMS Manual Probe objects.
#[repr(C)]
pub struct ManualProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

#[repr(C)]
pub struct KickProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

#[repr(C)]
pub struct HttpProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

#[repr(C)]
pub struct DnsProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

#[repr(C)]
pub struct TcpProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

#[repr(C)]
pub struct CustomProbe {
    _data: [u8; 0],
    _marker: core::marker::PhantomData<(*mut u8, core::marker::PhantomPinned)>,
}

pub type BProbe = BoxedHealthProbe;

#[link(name = "hams", kind = "dylib")]
unsafe extern "C" {
    /// Configure logging for HaMS
    pub fn hams_logger_init(param: LogParam) -> i32;

    pub fn hams_new(
        name: *const libc::c_char,
        version: *const libc::c_char,
        address: *const libc::c_char,
    ) -> *mut Hams;
    pub fn hams_free(hams: *mut Hams) -> i32;
    pub fn hams_start(hams: *mut Hams) -> i32;
    pub fn hams_drain(hams: *mut Hams) -> i32;
    pub fn hams_is_draining(hams: *mut Hams) -> i32;
    pub fn hams_bound_port(hams: *mut Hams) -> i32;
    pub fn hams_stop(hams: *mut Hams) -> i32;

    pub fn hams_register_shutdown(
        hams: *mut Hams,
        cb: extern "C" fn(*mut libc::c_void),
        state: *mut libc::c_void,
    ) -> i32;
    pub fn hams_deregister_shutdown(hams: *mut Hams) -> i32;

    pub fn hams_alive_insert(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_alive_insert_with_options(
        hams: *mut Hams,
        probe: *mut BProbe,
        timeout_ms: u64,
        cache_ttl_ms: u64,
    ) -> i32;
    pub fn hams_alive_remove(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_ready_insert(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_ready_insert_with_options(
        hams: *mut Hams,
        probe: *mut BProbe,
        timeout_ms: u64,
        cache_ttl_ms: u64,
    ) -> i32;
    pub fn hams_ready_remove(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_startup_insert(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_startup_insert_with_options(
        hams: *mut Hams,
        probe: *mut BProbe,
        timeout_ms: u64,
        cache_ttl_ms: u64,
    ) -> i32;
    pub fn hams_startup_remove(hams: *mut Hams, probe: *mut BProbe) -> i32;
    pub fn hams_startup_task_insert(
        hams: *mut Hams,
        probe: *mut BProbe,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> i32;
    pub fn hams_shutdown_task_insert(
        hams: *mut Hams,
        probe: *mut BProbe,
        retries: u32,
        sleep_ms: u64,
        timeout_ms: u64,
    ) -> i32;

    pub fn hams_register_prometheus(
        hams: *mut Hams,
        my_cb: extern "C" fn(state: *const c_void) -> *mut libc::c_char,
        my_cb_free: extern "C" fn(*mut libc::c_char),
        state: *const c_void,
    ) -> i32;
    pub fn hams_deregister_prometheus(hams: *mut Hams) -> i32;

    pub fn hams_version() -> *mut libc::c_char;
    pub fn hams_version_free(ptr: *mut libc::c_char);

    pub fn hams_last_error_length() -> libc::c_int;
    pub fn hams_last_error_message(buffer: *mut libc::c_char, length: libc::c_int) -> libc::c_int;
    pub fn hams_clear_last_error();

    pub fn probe_manual_new(name: *const libc::c_char, valid: bool) -> *mut ManualProbe;
    pub fn probe_manual_free(probe: *mut ManualProbe) -> i32;
    pub fn probe_manual_boxed(probe: *mut ManualProbe) -> *mut BProbe;
    pub fn probe_manual_enable(probe: *mut ManualProbe) -> i32;
    pub fn probe_manual_disable(probe: *mut ManualProbe) -> i32;
    pub fn probe_manual_toggle(probe: *mut ManualProbe) -> i32;
    pub fn probe_manual_check(probe: *mut ManualProbe) -> i32;

    pub fn probe_kick_new(name: *const libc::c_char, margin_ms: u64) -> *mut KickProbe;
    pub fn probe_kick_free(probe: *mut KickProbe) -> i32;
    pub fn probe_kick_boxed(probe: *mut KickProbe) -> *mut BProbe;
    pub fn probe_kick_kick(probe: *mut KickProbe) -> i32;

    pub fn probe_http_new(
        name: *const libc::c_char,
        url: *const libc::c_char,
        codes: *const u16,
        codes_len: usize,
    ) -> *mut HttpProbe;
    pub fn probe_http_free(probe: *mut HttpProbe) -> i32;
    pub fn probe_http_boxed(probe: *mut HttpProbe) -> *mut BProbe;

    pub fn probe_dns_new(name: *const libc::c_char, host: *const libc::c_char) -> *mut DnsProbe;
    pub fn probe_dns_free(probe: *mut DnsProbe) -> i32;
    pub fn probe_dns_boxed(probe: *mut DnsProbe) -> *mut BProbe;

    pub fn probe_tcp_new(
        name: *const libc::c_char,
        addr: *const libc::c_char,
        timeout_ms: u64,
    ) -> *mut TcpProbe;
    pub fn probe_tcp_free(probe: *mut TcpProbe) -> i32;
    pub fn probe_tcp_boxed(probe: *mut TcpProbe) -> *mut BProbe;

    pub fn probe_custom_new(
        name: *const libc::c_char,
        check_cb: Option<extern "C" fn(*const c_void) -> i32>,
        free_state_cb: Option<extern "C" fn(*mut c_void)>,
        state: *mut c_void,
    ) -> *mut CustomProbe;
    pub fn probe_custom_free(probe: *mut CustomProbe) -> i32;
    pub fn probe_custom_boxed(probe: *mut CustomProbe) -> *mut BProbe;

    pub fn probe_free(probe: *mut BProbe) -> i32;
}
