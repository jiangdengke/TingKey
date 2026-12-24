//! Relaunch this exact bundle through Launch Services after a user click.
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace,
    NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSBundle, NSError, ns_string};
use std::{
    fs::File,
    time::{Duration, Instant},
};

pub fn requested() -> bool {
    std::env::args_os().any(|arg| arg == "--resume-setup")
}

pub fn lock(mtm: MainThreadMarker, file: &File) -> Result<(), std::fs::TryLockError> {
    if !requested() {
        return file.try_lock();
    }
    // Register the successor with Launch Services *before* waiting. Otherwise
    // the old process can wait for our registration while we wait for its lock.
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            result => return result,
        }
    }
}

pub fn start(completed: fn(bool)) {
    let options = NSWorkspaceOpenConfiguration::configuration();
    options.setCreatesNewApplicationInstance(true);
    options.setAllowsRunningApplicationSubstitution(false);
    options.setAddsToRecentItems(false);
    options.setArguments(&NSArray::from_slice(&[ns_string!("--resume-setup")]));
    // AppKit copies this block and invokes it on a concurrent queue.
    let handler = block2::RcBlock::new(move |app: *mut NSRunningApplication, err: *mut NSError| {
        let launched = !app.is_null() && err.is_null();
        dispatch2::DispatchQueue::main().exec_async(move || completed(launched));
    });
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
        &NSBundle::mainBundle().bundleURL(),
        &options,
        Some(&handler),
    );
}
