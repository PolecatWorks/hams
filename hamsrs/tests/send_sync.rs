use hamsrs::ProbeManual;
use hamsrs::probes::{ProbeCustom, ProbeKick};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::Duration;

#[test]
fn test_manual_probe_send_sync() {
    let probe = ProbeManual::new("test_manual_send_sync", true).unwrap();

    let probe_clone = probe.clone();
    let handle = thread::spawn(move || {
        probe_clone.toggle().unwrap();
    });

    handle.join().unwrap();

    assert_eq!(probe.check().unwrap(), false);
}

#[test]
fn test_kick_probe_send_sync() {
    let probe = ProbeKick::new("test_kick_send_sync", Duration::from_secs(1)).unwrap();

    let probe_clone = probe.clone();
    let handle = thread::spawn(move || {
        probe_clone.kick().unwrap();
    });

    handle.join().unwrap();
}

#[test]
fn test_custom_probe_send_sync() {
    let healthy = Arc::new(AtomicBool::new(true));
    let healthy_clone = healthy.clone();
    let probe = ProbeCustom::new("test_custom_send_sync", move || {
        healthy_clone.load(Ordering::SeqCst)
    })
    .unwrap();

    let handle = thread::spawn(move || {
        let _keep = probe;
        healthy.store(false, Ordering::SeqCst);
    });

    handle.join().unwrap();
}
