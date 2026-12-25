// TODO: все root команды положить в демон

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use nix::unistd::{fork, setsid, ForkResult};

use crate::platforms::linux::LED;
use crate::platforms::server::UdpColorServer;

const E131_ADDR: &str = "127.0.0.1:5568";
const DDP_ADDR: &str = "127.0.0.1:4048";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Main,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectMode {
    Rainbow,
    Christmas,
    Breath { r: u8, g: u8, b: u8 },
    E131,
    Ddp,
}

impl EffectMode {
    pub fn to_command(self) -> String {
        match self {
            EffectMode::Rainbow => "rainbow".to_string(),
            EffectMode::Christmas => "christmas".to_string(),
            EffectMode::Breath { r, g, b } => format!("breath {} {} {}", r, g, b),
            EffectMode::E131 => "e131".to_string(),
            EffectMode::Ddp => "ddp".to_string(),
        }
    }

    fn parse(line: &str) -> Result<Self, String> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["rainbow"] => Ok(EffectMode::Rainbow),
            ["christmas"] => Ok(EffectMode::Christmas),
            ["e131"] => Ok(EffectMode::E131),
            ["ddp"] => Ok(EffectMode::Ddp),
            ["breath", r, g, b] => {
                let r = parse_channel(r, "red")?;
                let g = parse_channel(g, "green")?;
                let b = parse_channel(b, "blue")?;
                Ok(EffectMode::Breath { r, g, b })
            }
            _ => Err(format!("Unknown command '{}'", line)),
        }
    }
}

fn parse_channel(value: &str, name: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .map_err(|_| format!("Invalid {} value '{}'", name, value))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    SetMode(EffectMode),
    Stop,
}

impl Request {
    fn parse(line: &str) -> Result<Self, String> {
        if line == "stop" {
            Ok(Request::Stop)
        } else {
            EffectMode::parse(line).map(Request::SetMode)
        }
    }
}

impl Daemon {
    // Путь к pid
    fn pid_file(self) -> PathBuf {
        let name = match self {
            Daemon::Main => "clevo_rgb.pid",
            Daemon::Idle => "clevo-rgb-idle.pid",
        };
        Path::new("/run").join(name)
    }

    // Путь к сокету
    pub fn socket_path(self) -> PathBuf {
        let name = match self {
            Daemon::Main => "clevo_rgb.sock",
            Daemon::Idle => "clevo-rgb-idle.sock",
        };
        Path::new("/run").join(name)
    }

    // Плашки
    fn label(self) -> &'static str {
        match self {
            Daemon::Main => "Daemon",
            Daemon::Idle => "Idle daemon",
        }
    }

    // Запущен ли?
    pub fn is_running(self) -> bool {
        is_pid_alive(&self.pid_file())
    }

    // Спавн демона
    pub fn spawn<F>(self, worker: F) -> Result<(), String>
    where
        F: FnOnce(),
    {
        spawn_at(&self.pid_file(), self.label(), worker)
    }

    // Ok(true) — процесс остановлен, Ok(false) — демон не был запущен.
    pub fn stop(self) -> Result<bool, String> {
        // 1. Сначала пробуем попросить демона завершиться по-хорошему через сокет (работает без sudo)
        if let Ok(resp) = self.send_command("stop") {
            if resp == "ok" {
                let _ = fs::remove_file(self.pid_file());
                let _ = fs::remove_file(self.socket_path());
                println!("✓ {} stopped", self.label());
                return Ok(true);
            }
        }
        // 2. Fallback: если сокет не отвечает, пробуем добить по PID (сработает, если есть права)
        let stopped = try_stop(&self.pid_file(), self.label())?;
        if stopped {
            let _ = fs::remove_file(self.socket_path());
            println!("✓ {} stopped", self.label());
        }
        Ok(stopped)
    }

    pub fn send_command(self, command: &str) -> Result<String, String> {
        let path = self.socket_path();
        let mut stream = UnixStream::connect(&path).map_err(|e| {
            format!(
                "Failed to connect to {} socket {}: {}",
                self.label(),
                path.display(),
                e
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));

        writeln!(stream, "{}", command)
            .map_err(|e| format!("Failed to send command to {}: {}", self.label(), e))?;
        stream
            .flush()
            .map_err(|e| format!("Failed to flush command to {}: {}", self.label(), e))?;

        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|e| format!("Failed to read response from {}: {}", self.label(), e))?;
        Ok(response.trim().to_string())
    }

    pub fn switch_mode(self, mode: EffectMode) -> Result<(), String> {
        let response = self.send_command(&mode.to_command())?;
        if response == "ok" {
            Ok(())
        } else {
            Err(response)
        }
    }

    pub fn update_timeout(self, timeout: Duration) -> Result<(), String> {
        let response = self.send_command(&format!("timeout {}", timeout.as_secs_f64()))?;
        if response == "ok" {
            Ok(())
        } else {
            Err(response)
        }
    }
}

// Проверяет, жив ли процесс по PID. Если файл остался от мёртвого процесса — удаляет его.
fn is_pid_alive(pid_file: &Path) -> bool {
    let Ok(pid_str) = fs::read_to_string(pid_file) else {
        return false;
    };

    if let Ok(pid) = pid_str.trim().parse::<u32>() {
        if Path::new(&format!("/proc/{}", pid)).exists() {
            return true;
        }
    }

    let _ = fs::remove_file(pid_file);
    false
}

fn spawn_at<F>(pid_file: &Path, label: &str, worker: F) -> Result<(), String>
where
    F: FnOnce(),
{
    if is_pid_alive(pid_file) {
        return Err(format!("{} already running", label));
    }

    match unsafe { fork() }.map_err(|_| "Fork failed".to_string())? {
        ForkResult::Parent { child } => {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(pid_file)
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::PermissionDenied => {
                        format!(
                            "Permission denied creating PID file for {} (try running with sudo)",
                            label
                        )
                    }
                    std::io::ErrorKind::AlreadyExists => {
                        format!("{} is already running (PID file exists)", label)
                    }
                    _ => format!("Failed to create PID file for {}: {}", label, e),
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

fn try_stop(pid_file: &Path, label: &str) -> Result<bool, String> {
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
    Ok(true)
}

enum ActiveEffect {
    Rainbow {
        start: Instant,
    },
    Christmas {
        start: Instant,
    },
    Breath {
        start: Instant,
        base_r: u8,
        base_g: u8,
        base_b: u8,
    },
    E131(UdpColorServer),
    Ddp(UdpColorServer),
}

impl ActiveEffect {
    fn start(mode: EffectMode) -> Result<Self, String> {
        Ok(match mode {
            EffectMode::Rainbow => Self::Rainbow {
                start: Instant::now(),
            },
            EffectMode::Christmas => Self::Christmas {
                start: Instant::now(),
            },
            EffectMode::Breath { r, g, b } => Self::Breath {
                start: Instant::now(),
                base_r: r,
                base_g: g,
                base_b: b,
            },
            EffectMode::E131 => Self::E131(
                UdpColorServer::e131(E131_ADDR)
                    .map_err(|e| format!("Failed to bind E1.31 server on {}: {}", E131_ADDR, e))?,
            ),
            EffectMode::Ddp => Self::Ddp(
                UdpColorServer::ddp(DDP_ADDR)
                    .map_err(|e| format!("Failed to bind DDP server on {}: {}", DDP_ADDR, e))?,
            ),
        })
    }

    fn frame_interval(&self) -> Duration {
        match self {
            Self::Breath { .. } => Duration::from_millis(10),
            Self::E131(_) | Self::Ddp(_) => Duration::from_millis(1),
            Self::Rainbow { .. } | Self::Christmas { .. } => Duration::from_millis(16),
        }
    }

    fn tick(&mut self, now: Instant) -> Result<Option<(u8, u8, u8)>, String> {
        match self {
            Self::Rainbow { start } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                // Старая скорость: +0.002 hue за кадр ~16 мс => 0.125 оборота в секунду.
                let hue = (elapsed * 0.125).fract();
                Ok(Some(hsv_to_rgb(hue, 1.0, 1.0)))
            }
            Self::Christmas { start } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                // Значение phase плавно меняется от 0.0 до 1.0
                let phase = (elapsed * 2.5).sin() + 1.0;
                let phase = phase / 2.0;
                let gb = (255.0 * phase).round() as u8;
                Ok(Some((255, gb, gb)))
            }
            Self::Breath {
                start,
                base_r,
                base_g,
                base_b,
            } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                let phase = ((elapsed * 2.0).sin() + 1.0) / 2.0;
                let r = (*base_r as f32 * phase).round() as u8;
                let g = (*base_g as f32 * phase).round() as u8;
                let b = (*base_b as f32 * phase).round() as u8;
                Ok(Some((r, g, b)))
            }
            Self::E131(server) => {
                let mut color = None;
                server
                    .poll(|r, g, b| color = Some((r, g, b)))
                    .map_err(|e| format!("E1.31 server error: {}", e))?;
                Ok(color)
            }
            Self::Ddp(server) => {
                let mut color = None;
                server
                    .poll(|r, g, b| color = Some((r, g, b)))
                    .map_err(|e| format!("DDP server error: {}", e))?;
                Ok(color)
            }
        }
    }
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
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

/// Переключает текущий эффект и сбрасывает кэш последнего цвета.
/// Возвращает `true`, если демон должен завершиться.
fn apply_request(
    request: Request,
    active: &mut ActiveEffect,
    last_color: &mut Option<(u8, u8, u8)>,
) -> bool {
    match request {
        Request::Stop => true,
        Request::SetMode(mode) => {
            match ActiveEffect::start(mode) {
                Ok(new_effect) => {
                    *active = new_effect;
                    *last_color = None;
                }
                Err(e) => eprintln!("✗ {}", e),
            }
            false
        }
    }
}

fn write_led(r: u8, g: u8, b: u8) -> Result<(), String> {
    fs::write(LED, format!("{} {} {}", r, g, b))
        .map_err(|e| format!("Failed to write LED {}: {}", LED, e))
}

fn handle_client(mut stream: UnixStream, tx: Sender<Request>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }

    let response = match Request::parse(line.trim()) {
        Ok(request) => match tx.send(request) {
            Ok(()) => "ok\n".to_string(),
            Err(_) => "error: daemon is stopping\n".to_string(),
        },
        Err(e) => format!("error: {}\n", e),
    };
    let _ = stream.write_all(response.as_bytes());
}

// Один главный демон: держит Unix-сокет для смены эффектов и крутит активный
// эффект в одном потоке (вместо отдельного процесса на каждый эффект).
pub fn run_main_daemon(initial_mode: EffectMode) -> ! {
    let sock_path = Daemon::Main.socket_path();
    let _ = fs::remove_file(&sock_path);

    let listener = match UnixListener::bind(&sock_path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!(
                "✗ Failed to bind daemon socket {}: {}",
                sock_path.display(),
                e
            );
            std::process::exit(1);
        }
    };

    if let Err(e) = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o666)) {
        eprintln!("✗ Failed to set socket permissions: {}", e);
        let _ = fs::remove_file(&sock_path);
        std::process::exit(1);
    }

    let (tx, rx) = mpsc::channel::<Request>();
    let accept_tx = tx.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = accept_tx.clone();
            std::thread::spawn(move || handle_client(stream, tx));
        }
    });

    let mut active = match ActiveEffect::start(initial_mode) {
        Ok(effect) => effect,
        Err(e) => {
            eprintln!("✗ {}", e);
            let _ = fs::remove_file(&sock_path);
            std::process::exit(1);
        }
    };
    let mut last_color: Option<(u8, u8, u8)> = None;

    loop {
        let mut stop = false;
        while let Ok(request) = rx.try_recv() {
            if apply_request(request, &mut active, &mut last_color) {
                stop = true;
                break;
            }
        }
        if stop {
            break;
        }

        match active.tick(Instant::now()) {
            Ok(Some(color)) => {
                if last_color != Some(color) {
                    if let Err(e) = write_led(color.0, color.1, color.2) {
                        eprintln!("✗ {}", e);
                        break;
                    }
                    last_color = Some(color);
                }
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("✗ {}", e);
                break;
            }
        }

        match rx.recv_timeout(active.frame_interval()) {
            Ok(request) => {
                if apply_request(request, &mut active, &mut last_color) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = fs::remove_file(&sock_path);
    let _ = fs::remove_file(Daemon::Main.pid_file());
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    fn temp_pid_file(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "clevo-daemon-test-{}-{}.pid",
            std::process::id(),
            name
        ));
        let _ = fs::remove_file(&path);
        path
    }

    fn write_pid(path: &Path, pid: u32) {
        fs::write(path, pid.to_string()).unwrap();
    }

    #[test]
    fn missing_pid_file_is_not_running() {
        let path = temp_pid_file("missing");
        assert!(!is_pid_alive(&path));
        assert_eq!(try_stop(&path, "Test"), Ok(false));
    }

    #[test]
    fn corrupt_pid_file_is_cleaned_up() {
        let path = temp_pid_file("corrupt");

        fs::write(&path, "not-a-pid").unwrap();
        assert!(!is_pid_alive(&path));
        assert!(!path.exists(), "is_pid_alive should remove a corrupt file");

        fs::write(&path, "not-a-pid").unwrap();
        assert_eq!(try_stop(&path, "Test"), Err("Invalid PID file".to_string()));
        assert!(!path.exists(), "try_stop should remove a corrupt file");
    }

    #[test]
    fn dead_process_is_not_running_and_cleaned_up() {
        let path = temp_pid_file("dead");

        // Гарантированно мёртвый PID: запускаем процесс и дожидаемся его завершения.
        let mut child = Command::new("true").spawn().unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();

        write_pid(&path, dead_pid);
        assert!(!is_pid_alive(&path));
        assert!(!path.exists());

        write_pid(&path, dead_pid);
        assert_eq!(try_stop(&path, "Test"), Ok(false));
        assert!(!path.exists());
    }

    #[test]
    fn current_process_is_running() {
        let path = temp_pid_file("alive");
        write_pid(&path, std::process::id());

        assert!(is_pid_alive(&path));
        assert!(path.exists(), "live PID file must not be removed");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn spawn_refuses_when_already_running() {
        let path = temp_pid_file("spawn-busy");
        write_pid(&path, std::process::id());

        let result = spawn_at(&path, "Test", || {});
        assert_eq!(result, Err("Test already running".to_string()));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn stop_terminates_live_process() {
        let path = temp_pid_file("stop");

        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        write_pid(&path, child.id());

        assert_eq!(try_stop(&path, "Test"), Ok(true));
        assert!(!path.exists());

        let status = child.wait().unwrap();
        assert!(!status.success(), "sleep should be killed by SIGTERM");
    }

    #[test]
    fn main_daemon_uses_run_pid_file() {
        assert_eq!(
            Daemon::Main.pid_file(),
            Path::new("/run").join("clevo_rgb.pid")
        );
        assert_eq!(
            Daemon::Idle.pid_file(),
            Path::new("/run").join("clevo-rgb-idle.pid")
        );
    }

    #[test]
    fn effect_mode_command_roundtrip() {
        let modes = [
            EffectMode::Rainbow,
            EffectMode::Christmas,
            EffectMode::Breath { r: 1, g: 2, b: 3 },
            EffectMode::E131,
            EffectMode::Ddp,
        ];

        for mode in modes {
            assert_eq!(EffectMode::parse(&mode.to_command()), Ok(mode));
        }
    }

    #[test]
    fn rejects_unknown_and_invalid_commands() {
        assert!(Request::parse("").is_err());
        assert!(Request::parse("unknown").is_err());
        assert!(Request::parse("breath 1 2").is_err());
        assert!(Request::parse("breath 1 2 999").is_err());
        assert!(Request::parse("breath r g b").is_err());
        assert_eq!(Request::parse("stop"), Ok(Request::Stop));
    }

    #[test]
    fn socket_client_sends_mode_request() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || handle_client(server, tx));

        writeln!(client, "breath 10 20 30").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert_eq!(response.trim(), "ok");
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            Request::SetMode(EffectMode::Breath {
                r: 10,
                g: 20,
                b: 30
            })
        );
        handle.join().unwrap();
    }

    #[test]
    fn socket_client_gets_error_for_bad_command() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || handle_client(server, tx));

        writeln!(client, "not-a-command").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert!(response.trim().starts_with("error:"));
        assert!(rx.try_recv().is_err());
        handle.join().unwrap();
    }

    #[test]
    fn effect_frames_match_original_formulas() {
        let start = Instant::now();

        let mut rainbow = ActiveEffect::Rainbow { start };
        assert_eq!(
            rainbow.tick(start).unwrap(),
            Some(hsv_to_rgb(0.0, 1.0, 1.0))
        );
        assert_eq!(
            rainbow.tick(start + Duration::from_secs(2)).unwrap(),
            Some(hsv_to_rgb(0.25, 1.0, 1.0))
        );

        let mut christmas = ActiveEffect::Christmas { start };
        assert_eq!(christmas.tick(start).unwrap(), Some((255, 128, 128)));

        let mut breath = ActiveEffect::Breath {
            start,
            base_r: 100,
            base_g: 200,
            base_b: 50,
        };
        assert_eq!(breath.tick(start).unwrap(), Some((50, 100, 25)));
    }
}
