mod controller;
mod daemon;
mod idle;
mod wmi;

pub mod setup;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use daemon::Daemon;

use crate::platforms::commands::EffectMode;
use crate::platforms::name_color::get_color_by_name;
use crate::platforms::KeyboardBackend;
use crate::PerfProfile;

pub use daemon::run_daemon_from_env;

pub struct KeyboardController {
    controller: controller::KeyboardController,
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
        self.start_effect(EffectMode::Rainbow)
    }

    fn set_background_breath(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        self.start_effect(EffectMode::Breath { r, g, b })
    }

    fn set_background_christmas(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.start_effect(EffectMode::Christmas)
    }

    fn set_background_listen_e131(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.start_effect(EffectMode::E131)
    }

    fn set_background_listen_ddp(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.start_effect(EffectMode::Ddp)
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

        Daemon::Idle.spawn_idle(timeout)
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
        self.controller
            .set_profile(profile)
            .map_err(|e| format!("{:?}", e))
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
    fn start_effect(&self, mode: EffectMode) -> Result<(), String> {
        if Daemon::Main.is_running() {
            return Daemon::Main.switch_mode(mode);
        }

        let is_admin = unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 };
        if !is_admin {
            return Err("Administrator privileges are required to start the daemon\n".to_string());
        }

        Daemon::Main.spawn_effect(mode)
    }

    fn stop_daemon(&self) -> Result<(), String> {
        if Daemon::Main.stop()? {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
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

pub fn init_backend() -> Result<KeyboardController, String> {
    println!("Initializing WMI connection...");
    match controller::KeyboardController::new() {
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
