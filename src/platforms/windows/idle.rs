use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, HC_ACTION, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

const GAMMA: f32 = 2.2;
const FRAME_INTERVAL: Duration = Duration::from_millis(20);
pub(super) const MAX_BRIGHTNESS: u8 = 255;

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

static ACTIVITY: OnceLock<Arc<Activity>> = OnceLock::new();
static START: OnceLock<Instant> = OnceLock::new();

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        if let (Some(activity), Some(start)) = (ACTIVITY.get(), START.get()) {
            activity.mark_press(start.elapsed().as_millis() as u64);
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

/// Checks that a low-level keyboard hook can be installed.
///
/// Intended to run in the parent process before spawning the daemon, so
/// hook installation errors are reported synchronously to the user.
pub(super) fn check_keyboard_hook() -> Result<(), String> {
    let hook = unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        )
    };
    if hook.is_null() {
        return Err(format!(
            "Failed to install keyboard hook: {}",
            std::io::Error::last_os_error()
        ));
    }
    unsafe {
        UnhookWindowsHookEx(hook);
    }
    Ok(())
}

fn spawn_keyboard_hook(activity: Arc<Activity>, start: Instant) -> Result<(), String> {
    ACTIVITY
        .set(activity)
        .map_err(|_| "Keyboard hook already installed".to_string())?;
    START
        .set(start)
        .map_err(|_| "Keyboard hook already installed".to_string())?;

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        );
        if hook.is_null() {
            let _ = tx.send(Err(format!(
                "Failed to install keyboard hook: {}",
                std::io::Error::last_os_error()
            )));
            return;
        }
        let _ = tx.send(Ok(()));

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    });

    rx.recv()
        .map_err(|_| "Keyboard hook thread exited unexpectedly".to_string())?
}

// Idle-демон: слушает только клавиатуру через WH_KEYBOARD_LL и управляет
// яркостью (WMI SetKBLED), не трогая цвет. Мышь не сбрасывает таймер простоя.
pub(super) fn run_daemon<F>(
    timeout: Duration,
    initial_level: u8,
    mut apply: F,
) -> Result<(), String>
where
    F: FnMut(u8) -> Result<(), String>,
{
    let start = Instant::now();
    // 1 = «нажатие в t=0»: на старте подсветка активна и плавно идёт к полному уровню.
    let activity = Arc::new(Activity::new(1));
    spawn_keyboard_hook(Arc::clone(&activity), start)?;

    let mut fade = IdleFade::from_level(initial_level);
    let cfg = FadeConfig {
        timeout,
        ..FadeConfig::default()
    };
    let mut last_frame = Instant::now();
    let mut last_sent: Option<u8> = None;

    loop {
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
            apply(level)?;
            last_sent = Some(level);
        }

        if active || level != 0 {
            // Active or still fading: run at frame cadence (a key press wakes us early).
            activity.wait_for_timeout(FRAME_INTERVAL);
        } else {
            // Fully faded out and idle: no polling at all, sleep until a key press.
            activity.wait_for_change(generation);
            // Do not count the parked time as a fade-in frame.
            last_frame = Instant::now();
        }
    }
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
}
