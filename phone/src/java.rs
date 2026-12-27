//! What Java calls: `dev.hearth.phone.Watch`, the watcher of the PCs behind the notifications. `android/build.sh` builds
//! no other bindings, and a test in `watch.rs` holds these names to the methods of `Watch.java`.

use crate::watch::Watcher;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// A `JNIEnv*`, an object of Java's.
type Ptr = *mut c_void;

/// Whether the app is on the screen. It is told before anything is watched too.
static ON_SCREEN: AtomicBool = AtomicBool::new(false);
static WATCHER: Mutex<Option<Arc<Watcher>>> = Mutex::new(None);

fn watcher() -> MutexGuard<'static, Option<Arc<Watcher>>> {
    WATCHER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Places in the table of functions that a `JNIEnv` points to. They are fixed for good; see `jni.h`.
const NEW_STRING: usize = 163;
const GET_STRING_LENGTH: usize = 164;
const GET_STRING_REGION: usize = 220;

/// Function `slot` of the table of `env`.
///
/// # Safety
/// `env` is the calling thread's `JNIEnv*`.
unsafe fn table(env: Ptr, slot: usize) -> *const c_void {
    unsafe { *(*(env as *const *const *const c_void)).add(slot) }
}

/// A Java string's text.
///
/// # Safety
/// `env` is the calling thread's `JNIEnv*`, and `s` a string it was given, or null.
unsafe fn text_in(env: Ptr, s: Ptr) -> String {
    if env.is_null() || s.is_null() {
        return String::new();
    }
    type Length = unsafe extern "system" fn(Ptr, Ptr) -> i32;
    type Region = unsafe extern "system" fn(Ptr, Ptr, i32, i32, *mut u16);
    // SAFETY: the slots have these types, and `units` has room for all that is asked for.
    unsafe {
        let length: Length = std::mem::transmute::<*const c_void, Length>(table(env, GET_STRING_LENGTH));
        let region: Region = std::mem::transmute::<*const c_void, Region>(table(env, GET_STRING_REGION));
        let n = length(env, s).max(0);
        let mut units = vec![0u16; n as usize];
        region(env, s, 0, n, units.as_mut_ptr());
        String::from_utf16_lossy(&units)
    }
}

/// A new Java string; null when Java has no room for it.
///
/// # Safety
/// `env` is the calling thread's `JNIEnv*`.
unsafe fn text_out(env: Ptr, s: &str) -> Ptr {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    type New = unsafe extern "system" fn(Ptr, *const u16, i32) -> Ptr;
    let units: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: the slot has this type, and Java copies the units.
    unsafe {
        let new: New = std::mem::transmute::<*const c_void, New>(table(env, NEW_STRING));
        new(env, units.as_ptr(), i32::try_from(units.len()).unwrap_or(0))
    }
}

/// Watches the PCs kept in `files_dir`; once is enough.
#[no_mangle]
pub extern "system" fn Java_dev_hearth_phone_Watch_begin(env: Ptr, _class: Ptr, files_dir: Ptr) {
    // SAFETY: Java passed both.
    let dir = unsafe { text_in(env, files_dir) };
    let mut kept = watcher();
    if kept.is_none() && !dir.is_empty() {
        *kept = Some(Arc::new(Watcher::begin(Path::new(&dir), ON_SCREEN.load(Ordering::SeqCst))));
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_hearth_phone_Watch_look(_env: Ptr, _class: Ptr, on_screen: u8) {
    let kept = watcher();
    ON_SCREEN.store(on_screen != 0, Ordering::SeqCst);
    if let Some(watcher) = kept.as_ref() {
        watcher.look(on_screen != 0);
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_hearth_phone_Watch_retry(_env: Ptr, _class: Ptr) {
    if let Some(watcher) = watcher().as_ref() {
        watcher.retry();
    }
}

/// Waits for the next event, without holding up the others. Null once watching ended.
#[no_mangle]
pub extern "system" fn Java_dev_hearth_phone_Watch_next(env: Ptr, _class: Ptr) -> Ptr {
    let kept = watcher().clone();
    match kept.and_then(|watcher| watcher.next_event()) {
        // SAFETY: Java passed it.
        Some(event) => unsafe { text_out(env, &event) },
        None => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_dev_hearth_phone_Watch_end(_env: Ptr, _class: Ptr) {
    if let Some(watcher) = watcher().take() {
        watcher.end();
    }
}
