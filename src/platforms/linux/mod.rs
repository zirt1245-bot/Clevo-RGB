mod daemon;
mod idle;
mod input_monitor;
pub mod setup;
mod tuxedo_io;

use std::fs;
use std::fs::OpenOptions;
use std::path::Path;
use std::time::Duration;

use crate::name_color::get_color_by_name;
use crate::platforms::commands::{Commands, EffectMode, Request};
use crate::platforms::linux::tuxedo_io::TUXEDO_IO;
use crate::platforms::{Backend, Color};
use crate::PerfProfile;
use daemon::{run_main_daemon, Daemon};

pub const LED: &str =
    "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity";
const BRIGHTNESS: &str = "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/brightness";
const STATE_FILE: &str = "/var/lib/clevo-rgb-color";

pub struct KeyboardController;

impl Backend for KeyboardController {
    fn set_color(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        let color_str = format!("{} {} {}", r, g, b);
        let _ = fs::write(STATE_FILE, &color_str);
        fs::write(LED, &color_str).map_err(|e| format!("Failed to write color: {}", e))
    }

    fn run_command(&self, command: Commands) -> Result<(), String> {
        if Daemon::Main.is_running() {
            let response = Daemon::Main.send_command(&command.to_command())?;
            if response == "ok" {
                return Ok(());
            }
            return Err(response);
        }

        ensure_root()?;
        let request = Request::Command(command);
        Daemon::Main.spawn(move || run_main_daemon(request))
    }

    // TODO: добавить в state_file яркость, при включении проверять яркость в файле и от туда уже включать заданую яркость
    fn set_power(&self, on: bool) -> Result<(), String> {
        let value = if on { "255" } else { "0" };
        fs::write(BRIGHTNESS, value).map_err(|e| format!("Failed to set power: {}", e))
    }

    fn set_brightness(&self, level: &str) -> Result<(), String> {
        let new_brightness = match level {
            s if s.ends_with('%') => {
                // Процент: 50% → ~127
                let percent = s
                    .trim_end_matches('%')
                    .parse::<f32>()
                    .map_err(|_| "Invalid percentage")?;
                ((percent / 100.0) * 255.0) as u16
            }
            s => {
                // Абсолютное значение 0..=255
                s.parse::<u16>().map_err(|_| "Invalid brightness value")?
            }
        };

        let final_brightness = (new_brightness.min(255)) as u8;
        fs::write(BRIGHTNESS, final_brightness.to_string())
            .map_err(|e| format!("Failed to set brightness: {}", e))
    }

    fn set_background_rainbow(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.start_effect(EffectMode::Rainbow)
    }

    fn set_background_breath(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            Color::Rgb(r, g, b) => (r, g, b),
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
            return Daemon::Idle.update_timeout(timeout);
        }

        // Перед созданием дочернего процесса всё проверяется синхронно, чтобы ошибки могли быть доведены до сведения пользователя
        let initial_level = idle::read_brightness_level()?;
        input_monitor::check_keyboards()?;
        OpenOptions::new()
            .write(true)
            .open(BRIGHTNESS)
            .map_err(|e| format!("Failed to open {} for writing: {}", BRIGHTNESS, e))?;

        Daemon::Idle.spawn(move || idle::run_daemon(timeout, initial_level))
    }

    fn set_profile_ec(&self, profile: PerfProfile) -> Result<(), String> {
        tuxedo_io::profile_ec(profile)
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

    fn set_stop(&self) -> Result<(), String> {
        let main_stopped = Daemon::Main.stop()?;
        let idle_stopped = Daemon::Idle.stop()?;

        if main_stopped || idle_stopped {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    fn restore_state(&self) -> Result<(), String> {
        let (r, g, b) = load_rgb()?;
        self.set_color(Color::Rgb(r, g, b))
    }
}

impl KeyboardController {
    fn start_effect(&self, mode: EffectMode) -> Result<(), String> {
        if Daemon::Main.is_running() {
            return Daemon::Main.switch_mode(mode);
        }

        ensure_root()?;
        let request = Request::SetMode(mode);
        Daemon::Main.spawn(move || run_main_daemon(request))
    }

    fn stop_daemon(&self) -> Result<(), String> {
        if Daemon::Main.stop()? {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }
}

fn ensure_root() -> Result<(), String> {
    let is_root = unsafe { libc::geteuid() == 0 };
    if is_root {
        Ok(())
    } else {
        Err("Root privileges are required to start the daemon".to_string())
    }
}

fn load_rgb() -> Result<(u8, u8, u8), String> {
    let path = STATE_FILE;
    let content = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read state from {:?}: {}", path, e))?;

    let parts: Vec<&str> = content.split_whitespace().collect();
    if parts.len() != 3 {
        return Err(format!("Invalid state format in {:?}", path));
    }

    let r = parts[0].parse::<u8>().map_err(|_| "Invalid R value")?;
    let g = parts[1].parse::<u8>().map_err(|_| "Invalid G value")?;
    let b = parts[2].parse::<u8>().map_err(|_| "Invalid B value")?;

    Ok((r, g, b))
}

// Иницилизация
pub fn init_backend() -> Result<KeyboardController, String> {
    println!("Checking Tuxedo Driver...");

    if !Path::new(LED).exists() {
        return Err("✗ Backlight control file not found.\n\
             Install Tuxedo Linux Driver or check if /sys paths are accessible"
            .to_string());
    }

    if !Path::new(TUXEDO_IO).exists() {
        return Err("✗ Tuxedo I/O interface (/dev/tuxedo_io) not found. Make sure the tuxedo_io kernel module is loaded.".to_string());
    }

    println!("Tuxedo Driver detected");
    Ok(KeyboardController)
}
