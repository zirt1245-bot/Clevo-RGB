use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::daemon::Daemon;
use super::input_monitor;
use super::BRIGHTNESS;

pub const GAMMA: f32 = 2.2;
const FRAME_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy)]
struct ActivityState {
    /// Milliseconds since `start` plus one; 0 means no key press yet.
    last_press_ms: u64,
    /// Bumped on every key press, used to avoid lost wakeups on the condvar.
    generation: u64,
}

/// Shared key-press timestamp plus a condvar so the idle loop can sleep
/// without polling when the backlight is fully off.
struct Activity {
    state: Mutex<ActivityState>,
    changed: Condvar,
}

impl Activity {
    fn new(initial_last_press_ms: u64) -> Self {
        Self {
            state: Mutex::new(ActivityState {
                last_press_ms: initial_last_press_ms,
                generation: 0,
            }),
            changed: Condvar::new(),
        }
    }

    fn mark_press(&self, press_ms: u64) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.last_press_ms = press_ms.saturating_add(1);
        state.generation = state.generation.wrapping_add(1);
        self.changed.notify_all();
    }

    /// Wakes waiters without marking a key press (used for socket commands).
    fn notify(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.generation = state.generation.wrapping_add(1);
        self.changed.notify_all();
    }

    fn snapshot(&self) -> (u64, u64) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (state.last_press_ms, state.generation)
    }

    /// Blocks without timeout until a key press happens after `seen_generation`.
    fn wait_for_change(&self, seen_generation: u64) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while state.generation == seen_generation {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    fn wait_for_timeout(&self, timeout: Duration) {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = self
            .changed
            .wait_timeout(state, timeout)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FadeConfig {
    pub timeout: Duration,
    pub tau_in: f32,
    pub tau_out: f32,
}

impl Default for FadeConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            tau_in: 0.07,
            tau_out: 0.30,
        }
    }
}

/// Smooth brightness model for the idle effect.
///
/// `brightness` is stored in linear space (0.0..=1.0) and converted to a
/// gamma-corrected level (0..=255) on output. The current value is kept
/// between frames, so waking up mid-fade starts from the current state
/// instead of jumping to 0 or 1.
#[derive(Debug, Clone)]
pub struct IdleFade {
    brightness: f32,
}

impl IdleFade {
    /// Creates a model from the current backlight brightness level (0..=255).
    pub fn from_level(level: u8) -> Self {
        let normalized = (level as f32 / 255.0).clamp(0.0, 1.0);
        Self {
            brightness: normalized.powf(1.0 / GAMMA),
        }
    }

    #[cfg(test)]
    pub fn brightness(&self) -> f32 {
        self.brightness
    }

    /// Converts the current linear brightness into a gamma-corrected level.
    pub fn level(&self) -> u8 {
        (self.brightness.clamp(0.0, 1.0).powf(GAMMA) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    }

    /// Advances the model by `dt` and returns the resulting brightness level.
    ///
    /// `idle` is the time elapsed since the last key press (`Duration::MAX`
    /// when there has never been one).
    pub fn update(&mut self, dt: Duration, idle: Duration, cfg: &FadeConfig) -> u8 {
        let active = idle < cfg.timeout;
        let (goal, tau) = if active {
            (1.0_f32, cfg.tau_in)
        } else {
            (0.0_f32, cfg.tau_out)
        };

        // Clamp dt so suspend/resume or a stalled thread cannot cause a jump.
        let dt = dt.as_secs_f32().clamp(0.0, 0.1);
        let tau = tau.max(1e-4);
        let alpha = 1.0 - (-dt / tau).exp();

        self.brightness += (goal - self.brightness) * alpha;
        self.brightness = self.brightness.clamp(0.0, 1.0);

        let level = self.level();
        // Snap to the exact endpoint once the visible output has reached it.
        if level == 0 && goal == 0.0 {
            self.brightness = 0.0;
        } else if level == 255 && goal == 1.0 {
            self.brightness = 1.0;
        }
        level
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleRequest {
    SetTimeout(Duration),
}

impl IdleRequest {
    fn parse(line: &str) -> Result<Self, String> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["timeout", value] => {
                let seconds = value
                    .parse::<f64>()
                    .map_err(|_| format!("Invalid timeout '{}'", value))?;
                if !seconds.is_finite() || seconds <= 0.0 {
                    return Err("Timeout must be a positive number of seconds".to_string());
                }
                if seconds > 86_400.0 {
                    return Err("Timeout must not exceed 86400 seconds".to_string());
                }
                Ok(IdleRequest::SetTimeout(Duration::from_secs_f64(seconds)))
            }
            _ => Err(format!("Unknown command '{}'", line)),
        }
    }
}

fn handle_client(mut stream: UnixStream, tx: Sender<IdleRequest>, activity: Arc<Activity>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }

    let response = match IdleRequest::parse(line.trim()) {
        Ok(request) => match tx.send(request) {
            Ok(()) => {
                activity.notify();
                "ok\n".to_string()
            }
            Err(_) => "error: idle daemon is stopping\n".to_string(),
        },
        Err(e) => format!("error: {}\n", e),
    };
    let _ = stream.write_all(response.as_bytes());
}

// Idle-демон: слушает клавиатуру через evdev и управляет только яркостью (OFF_ON),
// не трогая цвет в LED. Может работать поверх любого цвета или другого эффекта.
pub(super) fn run_daemon(timeout: Duration, initial_level: u8) -> ! {
    let sock_path = Daemon::Idle.socket_path();
    let _ = fs::remove_file(&sock_path);
    let listener = match UnixListener::bind(&sock_path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!(
                "✗ Failed to bind idle daemon socket {}: {}",
                sock_path.display(),
                e
            );
            std::process::exit(1);
        }
    };

    let start = Instant::now();
    // 1 = «нажатие в t=0»: на старте подсветка активна и плавно идёт к текущему/полному уровню.
    let activity = Arc::new(Activity::new(1));
    let press_activity = Arc::clone(&activity);
    input_monitor::spawn_listeners(
        start,
        Arc::new(move |press_ms| press_activity.mark_press(press_ms)),
    );

    let (tx, rx) = mpsc::channel::<IdleRequest>();
    let listener_activity = Arc::clone(&activity);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            let activity = Arc::clone(&listener_activity);
            std::thread::spawn(move || handle_client(stream, tx, activity));
        }
    });

    let mut fade = IdleFade::from_level(initial_level);
    let mut cfg = FadeConfig {
        timeout,
        ..FadeConfig::default()
    };

    let mut last_frame = Instant::now();
    let mut last_sent: Option<u8> = None;

    loop {
        while let Ok(request) = rx.try_recv() {
            match request {
                IdleRequest::SetTimeout(new_timeout) => cfg.timeout = new_timeout,
            }
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last_frame);
        last_frame = now;

        let (raw, generation) = activity.snapshot();
        let now_ms = start.elapsed().as_millis() as u64;
        let idle = if raw == 0 {
            Duration::MAX
        } else {
            Duration::from_millis(now_ms.saturating_sub(raw - 1))
        };
        let active = idle < cfg.timeout;

        let level = fade.update(dt, idle, &cfg);
        if last_sent != Some(level) {
            if fs::write(BRIGHTNESS, level.to_string()).is_err() {
                break;
            }
            last_sent = Some(level);
        }

        if active || level != 0 {
            // Active or still fading: run at frame cadence (a key press wakes us early).
            activity.wait_for_timeout(FRAME_INTERVAL);
        } else {
            // Fully faded out and idle: no polling at all, sleep until a key press
            // or a socket command changes the timeout.
            activity.wait_for_change(generation);
            // Do not count the parked time as a fade-in frame.
            last_frame = Instant::now();
        }
    }

    let _ = fs::remove_file(&sock_path);
    std::process::exit(0);
}

pub(super) fn read_brightness_level() -> Result<u8, String> {
    let content = fs::read_to_string(BRIGHTNESS)
        .map_err(|e| format!("Failed to read brightness from {}: {}", BRIGHTNESS, e))?;
    content.trim().parse::<u8>().map_err(|_| {
        format!(
            "Invalid brightness value in {}: '{}'",
            BRIGHTNESS,
            content.trim()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    const FRAME: Duration = Duration::from_millis(20);

    #[test]
    fn activity_tracks_press_and_generation() {
        let activity = Activity::new(1);
        assert_eq!(activity.snapshot(), (1, 0));

        activity.mark_press(500);
        assert_eq!(activity.snapshot(), (501, 1));

        activity.mark_press(600);
        assert_eq!(activity.snapshot(), (601, 2));
    }

    #[test]
    fn activity_wait_returns_immediately_if_press_happened_before_wait() {
        let activity = Activity::new(1);
        let (_, generation) = activity.snapshot();
        activity.mark_press(50);

        let started = Instant::now();
        activity.wait_for_change(generation);
        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(activity.snapshot().0, 51);
    }

    #[test]
    fn activity_wait_wakes_on_press() {
        let activity = Arc::new(Activity::new(1));
        let (_, generation) = activity.snapshot();
        let notifier = Arc::clone(&activity);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            notifier.mark_press(123);
        });

        let started = Instant::now();
        activity.wait_for_change(generation);
        let elapsed = started.elapsed();
        handle.join().unwrap();

        assert!(elapsed >= Duration::from_millis(20));
        assert!(elapsed < Duration::from_secs(1));
        assert_eq!(activity.snapshot().0, 124);
    }

    #[test]
    fn starts_from_current_level() {
        let fade = IdleFade::from_level(0);
        assert_eq!(fade.level(), 0);

        let fade = IdleFade::from_level(255);
        assert_eq!(fade.level(), 255);

        let fade = IdleFade::from_level(128);
        assert!((fade.level() as i32 - 128).abs() <= 1);
    }

    #[test]
    fn active_fades_in_to_full() {
        let cfg = FadeConfig::default();
        let mut fade = IdleFade::from_level(0);
        let mut level = 0;

        for _ in 0..100 {
            level = fade.update(FRAME, Duration::ZERO, &cfg);
        }

        assert_eq!(level, 255);
        assert_eq!(fade.brightness(), 1.0);
    }

    #[test]
    fn starts_active_when_lit_and_stays_full_while_active() {
        let cfg = FadeConfig::default();
        let mut fade = IdleFade::from_level(255);

        for _ in 0..100 {
            assert_eq!(fade.update(FRAME, Duration::from_secs(1), &cfg), 255);
        }
    }

    #[test]
    fn fades_out_after_timeout_and_stays_off() {
        let cfg = FadeConfig::default();
        let mut fade = IdleFade::from_level(255);
        let idle = cfg.timeout;
        let mut previous = 255;

        for _ in 0..150 {
            let level = fade.update(FRAME, idle, &cfg);
            assert!(level <= previous, "brightness must not increase while idle");
            previous = level;
        }

        assert_eq!(previous, 0);
        assert_eq!(fade.brightness(), 0.0);

        // Already off: stays off and doesn't rise when idle.
        for _ in 0..50 {
            assert_eq!(fade.update(FRAME, idle, &cfg), 0);
        }
    }

    #[test]
    fn fade_out_is_visibly_monotonic_and_reaches_zero_quickly() {
        let cfg = FadeConfig::default();
        let mut fade = IdleFade::from_level(255);
        let mut steps = 0;

        while fade.update(FRAME, cfg.timeout, &cfg) != 0 {
            steps += 1;
            assert!(steps < 150, "fade-out took too long");
        }

        let seconds = steps as f32 * FRAME.as_secs_f32();
        assert!((0.4..=1.5).contains(&seconds), "fade-out took {seconds}s");
    }

    #[test]
    fn wakes_from_current_state_without_jump() {
        let cfg = FadeConfig::default();
        let mut fade = IdleFade::from_level(255);

        // Fade out partially.
        for _ in 0..15 {
            fade.update(FRAME, cfg.timeout, &cfg);
        }
        let before = fade.brightness();
        assert!(
            before > 0.0 && before < 1.0,
            "expected mid-fade, got {before}"
        );

        // A key press arrives: brightness must continue from the current value.
        let level_after = fade.update(FRAME, Duration::ZERO, &cfg);
        assert!(fade.brightness() >= before);
        // One 20ms frame moves only part of the way toward 1.0, never jumps there.
        assert!(fade.brightness() < 0.75);
        assert!(fade.brightness() - before < 0.25);
        assert!(level_after > 0);
    }

    #[test]
    fn clamps_large_dt() {
        let cfg = FadeConfig::default();
        let mut big = IdleFade::from_level(0);
        let mut capped = IdleFade::from_level(0);

        big.update(Duration::from_secs(10), Duration::ZERO, &cfg);
        capped.update(Duration::from_millis(100), Duration::ZERO, &cfg);

        assert!((big.brightness() - capped.brightness()).abs() < 1e-6);
        assert!(big.brightness() < 1.0);
    }

    #[test]
    fn parses_timeout_command() {
        assert_eq!(
            IdleRequest::parse("timeout 5"),
            Ok(IdleRequest::SetTimeout(Duration::from_secs(5)))
        );
        assert_eq!(
            IdleRequest::parse("  timeout   2.5  "),
            Ok(IdleRequest::SetTimeout(Duration::from_secs_f64(2.5)))
        );

        for bad in [
            "",
            "timeout",
            "timeout 0",
            "timeout -1",
            "timeout abc",
            "timeout NaN",
            "timeout inf",
            "timeout 999999",
            "unknown 5",
        ] {
            assert!(
                IdleRequest::parse(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn notify_wakes_parked_waiter_without_counting_press() {
        let activity = Arc::new(Activity::new(1));
        activity.mark_press(10);
        let (_, generation) = activity.snapshot();

        let notifier = Arc::clone(&activity);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            notifier.notify();
        });

        let started = Instant::now();
        activity.wait_for_change(generation);
        let elapsed = started.elapsed();
        handle.join().unwrap();

        assert!(elapsed >= Duration::from_millis(20));
        assert!(elapsed < Duration::from_secs(1));
        assert_eq!(
            activity.snapshot().0,
            11,
            "notify must not change last press"
        );
    }

    #[test]
    fn socket_client_sends_timeout_update() {
        use std::io::Read;

        let (mut client, server) = UnixStream::pair().unwrap();
        let activity = Arc::new(Activity::new(1));
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || handle_client(server, tx, activity));

        writeln!(client, "timeout 3.5").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert_eq!(response.trim(), "ok");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            IdleRequest::SetTimeout(Duration::from_secs_f64(3.5))
        );
        handle.join().unwrap();
    }

    #[test]
    fn socket_client_gets_error_for_bad_command() {
        use std::io::Read;

        let (mut client, server) = UnixStream::pair().unwrap();
        let activity = Arc::new(Activity::new(1));
        let (tx, rx) = mpsc::channel();
        let handle = thread::spawn(move || handle_client(server, tx, activity));

        writeln!(client, "timeout 0").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert!(response.trim().starts_with("error:"));
        assert!(rx.try_recv().is_err());
        handle.join().unwrap();
    }
}
