mod idle;
mod input_monitor;
pub mod setup;

use nix::unistd::{fork, setsid, ForkResult};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use crate::name_color::get_color_by_name;
use crate::platforms::server::{run_ddp_server, run_e131_server};
use crate::platforms::{Color, KeyboardBackend};

const LED: &str = "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity";
const OFF_ON: &str = "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/brightness";
const STATE_FILE: &str = "/var/lib/clevo-rgb-color";

fn get_pid_file() -> PathBuf {
    std::env::temp_dir().join("clevo_rgb.pid")
}

fn get_idle_pid_file() -> PathBuf {
    std::env::temp_dir().join("clevo-rgb-idle.pid")
}

pub struct KeyboardController;

impl KeyboardBackend for KeyboardController {
    fn set_color(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            super::Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            super::Color::Rgb(r, g, b) => (r, g, b),
        };

        let color_str = format!("{} {} {}", r, g, b);
        let _ = fs::write(STATE_FILE, &color_str);
        fs::write(LED, &color_str).map_err(|e| format!("Failed to write color: {}", e))
    }

    fn set_power(&self, on: bool) -> Result<(), String> {
        let value = if on { "255" } else { "0" };
        fs::write(OFF_ON, value).map_err(|e| format!("Failed to set power: {}", e))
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
        fs::write(OFF_ON, final_brightness.to_string())
            .map_err(|e| format!("Failed to set brightness: {}", e))
    }

    fn set_background_rainbow(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.spawn_daemon(|| run_rainbow_daemon())
    }

    fn set_background_breath(&self, color: super::Color) -> Result<(), String> {
        let (r, g, b) = match color {
            Color::Name(name) => get_color_by_name(name).map_err(|e| e.to_string())?,
            Color::Rgb(r, g, b) => (r, g, b),
        };
        self.spawn_daemon(move || run_breath_daemon(r, g, b))
    }

    fn set_background_christmas(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.spawn_daemon(|| run_christmas_daemon())
    }

    fn set_background_listen_e131(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.spawn_daemon(|| {
            let _ = run_e131_server("127.0.0.1:5568", |r, g, b| {
                let _ = fs::write(LED, format!("{} {} {}", r, g, b));
            });
            std::process::exit(0);
        })
    }

    fn set_background_listen_ddp(&self, on: bool) -> Result<(), String> {
        if !on {
            return self.stop_daemon();
        }
        self.spawn_daemon(|| {
            let _ = run_ddp_server("127.0.0.1:4048", |r, g, b| {
                let _ = fs::write(LED, format!("{} {} {}", r, g, b));
            });
            std::process::exit(0);
        })
    }

    fn set_background_idle(&self, on: bool, timeout: Duration) -> Result<(), String> {
        if !on {
            return self.stop_idle_daemon();
        }

        if self.is_idle_daemon_running() {
            return Err("Idle daemon already running".to_string());
        }

        // Перед созданием дочернего процесса всё проверяется синхронно, чтобы ошибки могли быть доведены до сведения пользователя
        let initial_level = idle::read_brightness_level()?;
        input_monitor::check_keyboards()?;
        OpenOptions::new()
            .write(true)
            .open(OFF_ON)
            .map_err(|e| format!("Failed to open {} for writing: {}", OFF_ON, e))?;

        self.spawn_idle_daemon(move || idle::run_daemon(timeout, initial_level))
    }

    fn is_idle_daemon_running(&self) -> bool {
        Self::is_pid_alive(&get_idle_pid_file())
    }

    fn stop_idle_daemon(&self) -> Result<(), String> {
        if Self::try_stop_pid_daemon(&get_idle_pid_file(), "Idle daemon")? {
            Ok(())
        } else {
            Err("No idle daemon running".to_string())
        }
    }

    fn set_stop(&self) -> Result<(), String> {
        let main_stopped = Self::try_stop_pid_daemon(&get_pid_file(), "Daemon")?;
        let idle_stopped = Self::try_stop_pid_daemon(&get_idle_pid_file(), "Idle daemon")?;

        if main_stopped || idle_stopped {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    fn is_daemon_running(&self) -> bool {
        Self::is_pid_alive(&get_pid_file())
    }

    fn stop_effect_daemon(&self) -> Result<(), String> {
        self.stop_daemon()
    }

    fn restore_state(&self) -> Result<(), String> {
        let (r, g, b) = load_rgb()?;
        self.set_color(Color::Rgb(r, g, b))
    }
}

impl KeyboardController {
    // Проверяет, жив ли процесс по PID. Если файл остался от мертвого процесса — удаляет его.
    fn is_pid_alive(pid_file: &Path) -> bool {
        let Ok(pid_str) = fs::read_to_string(pid_file) else {
            return false;
        };

        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            if let Ok(output) = Command::new("kill").arg("-0").arg(pid.to_string()).output() {
                if output.status.success() {
                    return true;
                }
            }
        }

        // Процесс мертв или файл поврежден — чистим за собой
        let _ = fs::remove_file(pid_file);
        false
    }

    // Единый метод запуска любого фонового режима
    fn spawn_daemon<F>(&self, worker: F) -> Result<(), String>
    where
        F: FnOnce(),
    {
        Self::spawn_daemon_at(&get_pid_file(), "Background daemon", worker)
    }

    fn spawn_idle_daemon<F>(&self, worker: F) -> Result<(), String>
    where
        F: FnOnce(),
    {
        Self::spawn_daemon_at(&get_idle_pid_file(), "Idle daemon", worker)
    }

    fn spawn_daemon_at<F>(pid_file: &Path, label: &str, worker: F) -> Result<(), String>
    where
        F: FnOnce(),
    {
        if Self::is_pid_alive(pid_file) {
            return Err(format!("{} already running", label));
        }

        match unsafe { fork() }.map_err(|_| "Fork failed".to_string())? {
            ForkResult::Parent { child } => {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(pid_file)
                    .map_err(|e| {
                        format!(
                            "Failed to create PID file ({} may already be running): {}",
                            label, e
                        )
                    })?;
                writeln!(file, "{}", child).map_err(|e| format!("Failed to write PID: {}", e))?;
                Ok(())
            }
            ForkResult::Child => {
                let _ = setsid();
                worker();
                std::process::exit(0);
            }
        }
    }

    fn stop_daemon(&self) -> Result<(), String> {
        if Self::try_stop_pid_daemon(&get_pid_file(), "Daemon")? {
            Ok(())
        } else {
            Err("No daemon running".to_string())
        }
    }

    fn try_stop_pid_daemon(pid_file: &Path, label: &str) -> Result<bool, String> {
        if !pid_file.exists() {
            return Ok(false);
        }

        let pid_str = fs::read_to_string(pid_file)
            .map_err(|e| format!("Failed to read PID file {}: {}", pid_file.display(), e))?;
        let pid = match pid_str.trim().parse::<u32>() {
            Ok(pid) => pid,
            Err(_) => {
                let _ = fs::remove_file(pid_file);
                return Err("Invalid PID file".to_string());
            }
        };

        // Проверяем, жив ли процесс, перед отправкой сигнала
        match Command::new("kill").arg("-0").arg(pid.to_string()).output() {
            Ok(output) if !output.status.success() => {
                // Процесс уже мёртв — просто чистим PID-файл
                let _ = fs::remove_file(pid_file);
                return Ok(false);
            }
            Err(e) => return Err(format!("Failed to check {} (PID {}): {}", label, pid, e)),
            _ => {}
        }

        let status = Command::new("kill")
            .arg(pid.to_string())
            .status()
            .map_err(|e| format!("Failed to kill {} (PID {}): {}", label, pid, e))?;

        if !status.success() {
            return Err(format!("Failed to stop {} (PID {})", label, pid));
        }

        let _ = fs::remove_file(pid_file);
        println!("✓ {} stopped", label);
        Ok(true)
    }
}

fn run_rainbow_daemon() -> ! {
    let mut hue = 0.0;
    loop {
        let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);
        let color_str = format!("{} {} {}", r, g, b);

        hue += 0.002;
        if hue >= 1.0 {
            hue = 0.0;
        }

        if fs::write(LED, &color_str).is_err() {
            break;
        }

        sleep(Duration::from_millis(16));
    }
    std::process::exit(0);
}

// Фоновый демон дыхания: плавно меняет яркость базового цвета по синусу.
fn run_breath_daemon(base_r: u8, base_g: u8, base_b: u8) -> ! {
    let start_time = std::time::Instant::now();
    loop {
        let elapsed = start_time.elapsed().as_secs_f32();
        let phase = (f32::sin(elapsed * 2.0) + 1.0) / 2.0;

        let r = (base_r as f32 * phase).round() as u8;
        let g = (base_g as f32 * phase).round() as u8;
        let b = (base_b as f32 * phase).round() as u8;

        if fs::write(LED, format!("{} {} {}", r, g, b)).is_err() {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::process::exit(0);
}

fn run_christmas_daemon() -> ! {
    let start_time = std::time::Instant::now();
    loop {
        let elapsed = start_time.elapsed().as_secs_f32();
        // Значение phase плавно меняется от 0.0 до 1.0
        let phase = (f32::sin(elapsed * 2.5) + 1.0) / 2.0;

        // Красный канал всегда на максимуме (есть и в белом, и в красном)
        let r = 255;
        // Зеленый и синий меняются от 255 (белый) до 0 (чистый красный)
        let gb = (255.0 * phase).round() as u8;

        if fs::write(LED, format!("{} {} {}", r, gb, gb)).is_err() {
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    std::process::exit(0);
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

pub fn init_backend() -> Result<KeyboardController, String> {
    println!("Checking Tuxedo Driver...");

    if !Path::new(LED).exists() {
        return Err("❌ Backlight control file not found.\n\
             Install Tuxedo Linux Driver or check if /sys paths are accessible"
            .to_string());
    }

    println!("Tuxedo Driver detected");
    Ok(KeyboardController)
}
