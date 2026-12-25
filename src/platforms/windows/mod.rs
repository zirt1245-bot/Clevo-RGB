mod daemon;
mod idle;
mod keyboard;
mod wmi;

pub mod setup;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::thread::sleep;
use std::time::{Duration, Instant};

use daemon::Daemon;

use crate::platforms::name_color::get_color_by_name;
use crate::platforms::KeyboardBackend;
use crate::PerfProfile;

pub struct KeyboardController {
    controller: keyboard::KeyboardController,
}

impl KeyboardBackend for KeyboardController {
    fn set_color(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        let result = self
            .controller
            .set_color(r, g, b)
            .map_err(|e| format!("{:?}", e));
        if result.is_ok() {
            save_state(r, g, b);
        }
        result
    }

    fn set_power(&self, on: bool) -> Result<(), String> {
        self.controller
            .set_power(on)
            .map_err(|e| format!("{:?}", e))
    }

    fn set_brightness(&self, level: &str) -> Result<(), String> {
        let value = parse_brightness(level)?;
        self.controller
            .set_brightness(value)
            .map_err(|e| format!("{:?}", e))
    }

    fn set_background_rainbow(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        Daemon::Main.spawn(&[])
    }

    fn set_background_breath(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        Daemon::Main.spawn(&[
            "--breath".to_string(),
            r.to_string(),
            g.to_string(),
            b.to_string(),
        ])
    }

    fn set_background_christmas(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        Daemon::Main.spawn(&["--christmas".to_string()])
    }

    fn set_background_listen_e131(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        Daemon::Main.spawn(&["--e131".to_string()])
    }

    fn set_background_listen_ddp(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        Daemon::Main.spawn(&["--ddp".to_string()])
    }

    fn set_background_idle(&self, on: bool, timeout: Duration) -> Result<(), String> {
        if !on {
            return self.stop_idle_daemon();
        }

        if Daemon::Idle.is_running() {
            return Err("Idle daemon already running".to_string());
        }

        // Проверяем установку хука синхронно, чтобы ошибка дошла до пользователя.
        idle::check_keyboard_hook()?;

        Daemon::Idle.spawn(&["--idle-ms".to_string(), timeout.as_millis().to_string()])
    }

    fn is_idle_daemon_running(&self) -> bool {
        Daemon::Idle.is_running()
    }

    fn stop_idle_daemon(&self) -> Result<(), String> {
        if Daemon::Idle.stop()? {
            Ok(())
        } else {
            Err("No idle daemon running".to_string())
        }
    }

    fn stop_effect_daemon(&self) -> Result<(), String> {
        self.stop_daemon()
    }

    fn set_stop(&self) -> Result<(), String> {
        let main_stopped = Daemon::Main.stop()?;
        let idle_stopped = Daemon::Idle.stop()?;

        if main_stopped || idle_stopped {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    fn is_daemon_running(&self) -> bool {
        Daemon::Main.is_running()
    }

    fn restore_state(&self) -> Result<(), String> {
        match load_state()? {
            Some((r, g, b)) => self
                .controller
                .set_color(r, g, b)
                .map_err(|e| format!("{:?}", e)),
            None => {
                println!("No saved color state found; nothing to restore");
                Ok(())
            }
        }
    }

    fn set_profile_ec(&self, profile: PerfProfile) -> Result<(), String> {
        println!("in developened");
        Ok(())
    }
}

pub(crate) fn data_dir() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("Clevo-RGB")
}

pub(crate) fn state_file_path() -> PathBuf {
    data_dir().join("state.txt")
}

fn parse_state(content: &str) -> Result<(u8, u8, u8), String> {
    let parts: Vec<&str> = content.split_whitespace().collect();
    if parts.len() != 3 {
        return Err("Invalid state format: expected 'R G B'".to_string());
    }

    let r = parts[0].parse::<u8>().map_err(|_| "Invalid R value")?;
    let g = parts[1].parse::<u8>().map_err(|_| "Invalid G value")?;
    let b = parts[2].parse::<u8>().map_err(|_| "Invalid B value")?;
    Ok((r, g, b))
}

fn load_state() -> Result<Option<(u8, u8, u8)>, String> {
    let path = state_file_path();
    match fs::read_to_string(&path) {
        Ok(content) => parse_state(&content).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "Failed to read state from {}: {}",
            path.display(),
            e
        )),
    }
}

fn save_state(r: u8, g: u8, b: u8) {
    let path = state_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&path, format!("{} {} {}", r, g, b));
}

impl KeyboardController {
    pub fn run_christmas(&self) {
        let start_time = Instant::now();
        loop {
            let elapsed = start_time.elapsed().as_secs_f32();
            let phase = (f32::sin(elapsed * 2.5) + 1.0) / 2.0;
            let r = 255;
            let gb = (255.0 * phase).round() as u8;
            if self.set_color(super::Color::Rgb(r, gb, gb)).is_err() {
                return;
            }
            sleep(Duration::from_millis(16));
        }
    }

    pub fn run_breath(&self, base_r: u8, base_g: u8, base_b: u8) {
        let start_time = Instant::now();

        loop {
            let elapsed = start_time.elapsed().as_secs_f32();

            let phase = (f32::sin(elapsed * 2.0) + 1.0) / 2.0;

            let r = (base_r as f32 * phase).round() as u8;
            let g = (base_g as f32 * phase).round() as u8;
            let b = (base_b as f32 * phase).round() as u8;

            if let Err(e) = self.set_color(super::Color::Rgb(r, g, b)) {
                eprintln!("✗ Error in the 'breath' cycle: {}", e);
                return;
            }

            sleep(Duration::from_millis(10));
        }
    }

    pub fn run_rainbow(&self) {
        let mut hue = 0.0;
        loop {
            let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);

            if self.set_color(super::Color::Rgb(r, g, b)).is_err() {
                break;
            }

            hue += 0.002;
            if hue > 1.0 {
                hue = 0.0;
            }

            thread::sleep(Duration::from_millis(16));
        }
    }

    fn stop_daemon(&self) -> Result<(), String> {
        if Daemon::Main.stop()? {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    pub fn run_idle(&self, timeout: Duration) -> Result<(), String> {
        idle::run_daemon(timeout, idle::MAX_BRIGHTNESS, |level| {
            self.controller
                .set_brightness(level)
                .map_err(|e| format!("{:?}", e))
        })
    }
}

fn parse_brightness(input: &str) -> Result<u8, String> {
    let input = input.trim();
    if let Some(percent) = input.strip_suffix('%') {
        let percent = percent
            .parse::<f32>()
            .map_err(|_| "Invalid brightness percentage".to_string())?;
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err("Brightness percentage must be between 0 and 100".to_string());
        }
        Ok(((percent / 100.0) * 255.0).round() as u8)
    } else {
        let value = input
            .parse::<u16>()
            .map_err(|_| "Invalid brightness value; use 0-255 or 0%-100%".to_string())?;
        if value > 255 {
            return Err("Brightness must be between 0 and 255".to_string());
        }
        Ok(value as u8)
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let i = (h * 6.0).floor() as i32;
    let f = h * 6.0 - i as f32;

    let p = (v * (1.0 - s) * 255.0) as u8;
    let q = (v * (1.0 - s * f) * 255.0) as u8;
    let t = (v * (1.0 - s * (1.0 - f)) * 255.0) as u8;
    let v_u8 = (v * 255.0) as u8;

    match i % 6 {
        0 => (v_u8, t, p),
        1 => (q, v_u8, p),
        2 => (p, v_u8, t),
        3 => (p, q, v_u8),
        4 => (t, p, v_u8),
        _ => (v_u8, p, q),
    }
}

pub fn init_backend() -> Result<KeyboardController, String> {
    println!("Initializing WMI connection...");
    match keyboard::KeyboardController::new() {
        Ok(kb) => {
            println!("Connected to CLEVO_GET WMI endpoint");
            Ok(KeyboardController { controller: kb })
        }
        Err(e) => {
            eprintln!("Failed to connect to WMI: {:?}", e);
            eprintln!("Make sure you are running as Administrator");
            Err(format!("WMI initialization failed: {:?}", e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hsv_red() {
        // h=0, s=1, v=1 → pure red
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), (255, 0, 0));
    }

    #[test]
    fn test_hsv_green() {
        // h=1/3, s=1, v=1 → pure green
        assert_eq!(hsv_to_rgb(1.0 / 3.0, 1.0, 1.0), (0, 255, 0));
    }

    #[test]
    fn test_hsv_blue() {
        // h=2/3, s=1, v=1 → pure blue
        assert_eq!(hsv_to_rgb(2.0 / 3.0, 1.0, 1.0), (0, 0, 255));
    }

    #[test]
    fn test_hsv_white_when_saturation_zero() {
        // s=0 → grayscale, v=1 → white
        assert_eq!(hsv_to_rgb(0.5, 0.0, 1.0), (255, 255, 255));
        assert_eq!(hsv_to_rgb(0.0, 0.0, 1.0), (255, 255, 255));
    }

    #[test]
    fn test_hsv_black_when_value_zero() {
        // v=0 → black regardless of hue/saturation
        assert_eq!(hsv_to_rgb(0.0, 1.0, 0.0), (0, 0, 0));
        assert_eq!(hsv_to_rgb(0.5, 1.0, 0.0), (0, 0, 0));
    }

    #[test]
    fn test_hsv_wraps_at_one() {
        // h=1.0 should wrap to same as h=0.0
        assert_eq!(hsv_to_rgb(1.0, 1.0, 1.0), hsv_to_rgb(0.0, 1.0, 1.0));
    }

    #[test]
    fn test_hsv_half_brightness() {
        // v=0.5 → colors at half intensity
        assert_eq!(hsv_to_rgb(0.0, 1.0, 0.5), (127, 0, 0));
    }

    #[test]
    fn test_parse_brightness_raw() {
        assert_eq!(parse_brightness("0"), Ok(0));
        assert_eq!(parse_brightness("128"), Ok(128));
        assert_eq!(parse_brightness("255"), Ok(255));
    }

    #[test]
    fn test_parse_brightness_percent() {
        assert_eq!(parse_brightness("0%"), Ok(0));
        assert_eq!(parse_brightness("50%"), Ok(128));
        assert_eq!(parse_brightness("100%"), Ok(255));
    }

    #[test]
    fn test_parse_brightness_invalid() {
        assert!(parse_brightness("256").is_err());
        assert!(parse_brightness("-1").is_err());
        assert!(parse_brightness("101%").is_err());
        assert!(parse_brightness("-5%").is_err());
        assert!(parse_brightness("abc").is_err());
    }

    #[test]
    fn test_parse_state() {
        assert_eq!(parse_state("255 128 0"), Ok((255, 128, 0)));
        assert_eq!(parse_state("12\t34 56\r\n"), Ok((12, 34, 56)));
        assert!(parse_state("").is_err());
        assert!(parse_state("1 2").is_err());
        assert!(parse_state("1 2 3 4").is_err());
        assert!(parse_state("256 0 0").is_err());
        assert!(parse_state("a b c").is_err());
    }
}
