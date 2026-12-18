use evdev::{Device, EventType, KeyCode};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const RESCAN_INTERVAL: Duration = Duration::from_secs(2);

fn event_paths() -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = match fs::read_dir("/dev/input") {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("event"))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    paths.sort();
    paths
}

fn is_keyboard(device: &Device) -> bool {
    device
        .supported_keys()
        .is_some_and(|keys| keys.contains(KeyCode::KEY_A))
}

/// Checks that at least one keyboard event device can be opened for reading.
///
/// Intended to run in the parent process before spawning the daemon, so
/// permission problems are reported synchronously to the user.
pub fn check_keyboards() -> Result<(), String> {
    let paths = event_paths();
    if paths.is_empty() {
        return Err(
            "No input event devices found in /dev/input/event* (is evdev available?)".to_string(),
        );
    }

    let mut permission_denied = 0usize;
    for path in &paths {
        match Device::open(path) {
            Ok(device) => {
                if is_keyboard(&device) {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                permission_denied += 1;
            }
            Err(_) => {}
        }
    }

    if permission_denied > 0 {
        Err(
            "No readable keyboard devices found. Add your user to the 'input' group \
             (usermod -aG input $USER, then re-login) or run from a local desktop session"
                .to_string(),
        )
    } else {
        Err("No keyboard input devices found in /dev/input".to_string())
    }
}

/// Starts a background thread that watches keyboard devices and calls
/// `on_press` with milliseconds elapsed since `start` whenever a key is
/// pressed or auto-repeated.
///
/// Only reads devices (never grabs them), so normal typing is unaffected.
pub fn spawn_listeners(start: Instant, on_press: Arc<dyn Fn(u64) + Send + Sync>) {
    thread::spawn(move || {
        let opened: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));

        loop {
            for path in event_paths() {
                if lock_set(&opened).contains(&path) {
                    continue;
                }

                let Ok(device) = Device::open(&path) else {
                    continue;
                };
                if !is_keyboard(&device) {
                    continue;
                }
                if !lock_set(&opened).insert(path.clone()) {
                    continue;
                }

                let opened_for_thread = Arc::clone(&opened);
                let path_for_thread = path.clone();
                let on_press_for_thread = Arc::clone(&on_press);
                thread::spawn(move || {
                    read_device(device, start, on_press_for_thread);
                    lock_set(&opened_for_thread).remove(&path_for_thread);
                });
            }

            thread::sleep(RESCAN_INTERVAL);
        }
    });
}

fn read_device(mut device: Device, start: Instant, on_press: Arc<dyn Fn(u64) + Send + Sync>) {
    loop {
        let Ok(events) = device.fetch_events() else {
            return;
        };

        for event in events {
            if event.event_type() != EventType::KEY {
                continue;
            }

            // 1 = press, 2 = auto-repeat, 0 = release.
            if matches!(event.value(), 1 | 2) {
                let press_ms = start.elapsed().as_millis() as u64;
                on_press(press_ms);
            }
        }
    }
}

fn lock_set(set: &Arc<Mutex<HashSet<PathBuf>>>) -> std::sync::MutexGuard<'_, HashSet<PathBuf>> {
    set.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
