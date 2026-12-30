use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use nix::unistd::{fork, setsid, ForkResult};

use crate::platforms::commands::process_pending_request;
use crate::platforms::commands::{ActiveEffect, PendingRequest, Request};
use crate::platforms::linux::{KeyboardController, LED};

pub(super) const MAIN_SOCKET_PATH: &str = "/run/clevo_ctl.sock";
const SD_LISTEN_FDS_START: i32 = 3;

// Main-демоном управляет systemd через socket activation.
// Через этот enum пока запускается только idle-демон.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Idle,
}

impl Daemon {
    // Путь к pid
    fn pid_file(self) -> PathBuf {
        Path::new("/run").join("clevo-ctl-idle.pid")
    }

    // Путь к сокету
    pub fn socket_path(self) -> PathBuf {
        Path::new("/run").join("clevo-ctl-idle.sock")
    }

    // Плашки
    fn label(self) -> &'static str {
        "Idle daemon"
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
        send_command_to(&self.socket_path(), self.label(), command)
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

fn send_command_on_stream(
    stream: &mut UnixStream,
    label: &str,
    command: &str,
) -> Result<String, String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));

    writeln!(stream, "{}", command)
        .map_err(|e| format!("Failed to send command to {}: {}", label, e))?;
    stream
        .flush()
        .map_err(|e| format!("Failed to flush command to {}: {}", label, e))?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| format!("Failed to read response from {}: {}", label, e))?;
    Ok(response.trim().to_string())
}

fn send_command_to(path: &Path, label: &str, command: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(path).map_err(|e| {
        format!(
            "Failed to connect to {} socket {}: {}",
            label,
            path.display(),
            e
        )
    })?;
    send_command_on_stream(&mut stream, label, command)
}

pub fn send_main_command(command: &str) -> Result<(), String> {
    let response = send_command_to(Path::new(MAIN_SOCKET_PATH), "Daemon", command)
        .map_err(|e| format!("{} (is clevo-ctl.socket enabled?)", e))?;
    if response == "ok" {
        Ok(())
    } else {
        Err(response)
    }
}

// Ok(true) — демон остановлен, Ok(false) — сокет не найден/не активен.
pub fn stop_main_daemon() -> Result<bool, String> {
    let path = Path::new(MAIN_SOCKET_PATH);
    let mut stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(false);
        }
        Err(e) => {
            return Err(format!(
                "Failed to connect to Daemon socket {}: {}",
                path.display(),
                e
            ));
        }
    };

    let response = send_command_on_stream(&mut stream, "Daemon", "stop")?;
    if response == "ok" {
        println!("✓ Daemon stopped");
        Ok(true)
    } else {
        Err(response)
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

fn write_led(r: u8, g: u8, b: u8) -> Result<(), String> {
    fs::write(LED, format!("{} {} {}", r, g, b))
        .map_err(|e| format!("Failed to write LED {}: {}", LED, e))
}

fn handle_client(mut stream: UnixStream, tx: Sender<PendingRequest>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }

    match Request::parse(line.trim()) {
        Ok(Request::Stop) => {
            // Сначала отвечаем, потом будим главный цикл: он может сразу
            // завершить процесс, не успев отправить ответ.
            let _ = stream.write_all(b"ok\n");
            let _ = stream.flush();
            let _ = tx.send(PendingRequest {
                request: Request::Stop,
                reply: None,
            });
        }
        Ok(request) => {
            let (reply_tx, reply_rx) = mpsc::channel();
            if tx
                .send(PendingRequest {
                    request,
                    reply: Some(reply_tx),
                })
                .is_err()
            {
                let _ = stream.write_all(b"error: daemon is stopping\n");
                return;
            }

            let response = match reply_rx.recv() {
                Ok(Ok(())) => "ok\n".to_string(),
                Ok(Err(e)) => format!("error: {}\n", e),
                Err(_) => "error: daemon stopped\n".to_string(),
            };
            let _ = stream.write_all(response.as_bytes());
        }
        Err(e) => {
            let response = format!("error: {}\n", e);
            let _ = stream.write_all(response.as_bytes());
        }
    }
}

// Берём listening-сокет, который systemd передал сервису при socket activation.
fn take_systemd_listener() -> Result<UnixListener, String> {
    let current_pid = std::process::id().to_string();
    match std::env::var("LISTEN_PID") {
        Ok(pid) if pid == current_pid => {}
        _ => {
            return Err(
                "Main daemon must be started by systemd socket activation (clevo-ctl.socket)"
                    .to_string(),
            );
        }
    }

    let fds = std::env::var("LISTEN_FDS")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(0);
    if fds != 1 {
        return Err(format!(
            "Expected exactly one socket from systemd, got {}",
            fds
        ));
    }

    let listener = unsafe { UnixListener::from_raw_fd(SD_LISTEN_FDS_START) };
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("Failed to configure systemd socket: {}", e))?;
    listener
        .local_addr()
        .map_err(|e| format!("Invalid systemd socket fd {}: {}", SD_LISTEN_FDS_START, e))?;
    Ok(listener)
}

// Один главный демон: получает Unix-сокет от systemd, выполняет команды
// и крутит активный эффект в одном потоке.
pub fn run_main_daemon() -> ! {
    let listener = match take_systemd_listener() {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("✗ {}", e);
            std::process::exit(1);
        }
    };

    let (tx, rx) = mpsc::channel::<PendingRequest>();
    let accept_tx = tx.clone();
    std::thread::spawn(move || loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let tx = accept_tx.clone();
                std::thread::spawn(move || handle_client(stream, tx));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                eprintln!("✗ Failed to accept daemon connection: {}", e);
                let _ = accept_tx.send(PendingRequest {
                    request: Request::Stop,
                    reply: None,
                });
                break;
            }
        }
    });

    let kb = KeyboardController;
    let mut active: Option<ActiveEffect> = None;
    let mut last_color: Option<(u8, u8, u8)> = None;

    loop {
        let mut stop = false;
        while let Ok(pending) = rx.try_recv() {
            if process_pending_request(pending, &mut active, &mut last_color, &kb) {
                stop = true;
                break;
            }
        }
        if stop {
            break;
        }

        if let Some(effect) = active.as_mut() {
            match effect.tick(Instant::now()) {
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
        }

        let pending = match active.as_ref() {
            Some(effect) => match rx.recv_timeout(effect.frame_interval()) {
                Ok(pending) => Some(pending),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(pending) => Some(pending),
                Err(_) => break,
            },
        };

        if let Some(pending) = pending {
            if process_pending_request(pending, &mut active, &mut last_color, &kb) {
                break;
            }
        }
    }

    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms::commands::EffectMode;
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
    fn idle_daemon_uses_run_paths() {
        assert_eq!(
            Daemon::Idle.pid_file(),
            Path::new("/run").join("clevo-ctl-idle.pid")
        );
        assert_eq!(
            Daemon::Idle.socket_path(),
            Path::new("/run").join("clevo-ctl-idle.sock")
        );
    }

    #[test]
    fn socket_client_sends_mode_request_and_waits_for_result() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || handle_client(server, tx));

        writeln!(client, "breath 10 20 30").unwrap();
        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            pending.request,
            Request::SetMode(EffectMode::Breath {
                r: 10,
                g: 20,
                b: 30
            })
        );
        pending.reply.unwrap().send(Ok(())).unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert_eq!(response.trim(), "ok");
        handle.join().unwrap();
    }

    #[test]
    fn socket_client_receives_command_error() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || handle_client(server, tx));

        writeln!(client, "color 1 2 3").unwrap();
        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        pending
            .reply
            .unwrap()
            .send(Err("Failed to write LED".to_string()))
            .unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert_eq!(response.trim(), "error: Failed to write LED");
        handle.join().unwrap();
    }

    #[test]
    fn socket_stop_replies_immediately_without_result_channel() {
        let (mut client, server) = UnixStream::pair().unwrap();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || handle_client(server, tx));

        writeln!(client, "stop").unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert_eq!(response.trim(), "ok");
        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(pending.request, Request::Stop);
        assert!(pending.reply.is_none());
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
}
