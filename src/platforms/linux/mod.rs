mod daemon;
mod idle;
mod input_monitor;
mod led;
mod module;
pub mod setup;

use std::fs;
use std::path::Path;
use std::time::Duration;

use crate::name_color::get_color_by_name;
use crate::platforms::commands::{parse_brightness, Commands, EffectMode, Request};
use crate::platforms::{Backend, Color};
use crate::PerfProfile;
pub use daemon::run_main_daemon;
use daemon::{send_main_command, stop_main_daemon, Daemon};

pub(super) const STATE_FILE: &str = "/var/lib/clevo-ctl-color";
pub(super) const BRIGHTNESS_FILE: &str = "/var/lib/clevo-ctl-brightness";

pub struct Controller;

impl Backend for Controller {
    fn set_color(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        let color_str = format!("{} {} {}", r, g, b);
        let result = led::set_color(r, g, b);
        if result.is_ok() {
            let _ = fs::write(STATE_FILE, &color_str);
        }
        result
    }

    fn run_command(&self, command: Commands) -> Result<(), String> {
        send_main_command(&command.to_command())
    }

    fn run_request(&self, command: Request) -> Result<(), String> {
        send_main_command(&command.to_command())
    }

    fn set_power(&self, on: bool) -> Result<(), String> {
        led::set_power(on)
    }

    fn set_brightness(&self, level: &str) -> Result<(), String> {
        let final_brightness = parse_brightness(level)?;
        led::set_brightness(final_brightness)?;
        let _ = fs::write(BRIGHTNESS_FILE, final_brightness.to_string());
        Ok(())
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
        let initial_level = read_brightness_level()?;
        input_monitor::check_keyboards()?;

        Daemon::Idle.spawn(move || idle::run_daemon(timeout, initial_level))
    }

    fn set_profile_ec(&self, profile: PerfProfile) -> Result<(), String> {
        module::profile_ec(profile)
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
        let main_stopped = stop_main_daemon()?;
        let idle_stopped = Daemon::Idle.stop()?;

        if main_stopped || idle_stopped {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    fn restore_state(&self) -> Result<(), String> {
        let (r, g, b) = load_rgb()?;
        let brightness = read_brightness_level()?;

        self.set_color(Color::Rgb(r, g, b))?;
        led::set_brightness(brightness)
    }
}

impl Controller {
    fn start_effect(&self, mode: EffectMode) -> Result<(), String> {
        send_main_command(&mode.to_command())
    }

    fn stop_daemon(&self) -> Result<(), String> {
        if stop_main_daemon()? {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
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

pub(super) fn read_brightness_level() -> Result<u8, String> {
    match fs::read_to_string(BRIGHTNESS_FILE) {
        Ok(content) => content.trim().parse::<u8>().map_err(|_| {
            format!(
                "Invalid brightness value in {}: '{}'",
                BRIGHTNESS_FILE,
                content.trim()
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(255),
        Err(e) => Err(format!(
            "Failed to read brightness from {}: {}",
            BRIGHTNESS_FILE, e
        )),
    }
}

// Иницилизация
pub fn init_backend() -> Result<Controller, String> {
    println!("Checking Clevo control interface...");

    if !Path::new(module::DEVICE).exists() {
        return Err("✗ Clevo control interface (/dev/clevo_ctl) not found. Make sure the clevo_ctl_module kernel module is loaded.".to_string());
    }

    println!("Clevo control interface detected");
    Ok(Controller)
}
