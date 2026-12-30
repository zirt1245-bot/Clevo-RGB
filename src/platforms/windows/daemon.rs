use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    LocalFree, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use super::{controller, idle};
use crate::platforms::commands::{process_pending_request, ActiveEffect, PendingRequest, Request};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DETACHED_PROCESS: u32 = 0x00000008;

const DAEMON_ROLE_ENV: &str = "CLEVO_CTL_DAEMON_ROLE";
const DAEMON_IDLE_MS_ENV: &str = "CLEVO_CTL_DAEMON_IDLE_MS";

const PIPE_NAME: &str = r"\\.\pipe\clevo_ctl";
// Аналог chmod 0666 у Unix-сокета: SYSTEM/Administrators — полный доступ,
// обычные локальные пользователи — чтение/запись команд.
const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;AU)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Main,
    Idle,
}

impl Daemon {
    fn pid_file(self) -> PathBuf {
        let name = match self {
            Daemon::Main => "clevo_ctl.pid",
            Daemon::Idle => "clevo-ctl-idle.pid",
        };
        std::env::temp_dir().join(name)
    }

    fn label(self) -> &'static str {
        match self {
            Daemon::Main => "Daemon",
            Daemon::Idle => "Idle daemon",
        }
    }

    pub fn is_running(self) -> bool {
        is_service_alive(&self.pid_file())
    }

    pub fn spawn_main(self) -> Result<(), String> {
        debug_assert_eq!(self, Daemon::Main);
        let envs = [(DAEMON_ROLE_ENV, "main".to_string())];
        spawn_at(&envs, &self.pid_file(), self.label())
    }

    pub fn spawn_idle(self, timeout: Duration) -> Result<(), String> {
        debug_assert_eq!(self, Daemon::Idle);
        let envs = [
            (DAEMON_ROLE_ENV, "idle".to_string()),
            (DAEMON_IDLE_MS_ENV, timeout.as_millis().to_string()),
        ];
        spawn_at(&envs, &self.pid_file(), self.label())
    }

    // Ok(true) — процесс остановлен, Ok(false) — демон не был запущен.
    pub fn stop(self) -> Result<bool, String> {
        // Main-демон сначала просим завершиться по-хорошему через pipe.
        if self == Daemon::Main && self.is_running() {
            if let Ok(resp) = self.send_command("stop") {
                if resp == "ok" {
                    let _ = fs::remove_file(self.pid_file());
                    println!("✓ {} stopped", self.label());
                    return Ok(true);
                }
            }
        }

        let stopped = stop_service(&self.pid_file(), self.label())?;
        if stopped {
            println!("✓ {} stopped", self.label());
        }
        Ok(stopped)
    }

    pub fn send_command(self, command: &str) -> Result<String, String> {
        let mut pipe = open_client_pipe()
            .map_err(|e| format!("Failed to connect to {}: {}", self.label(), e))?;

        writeln!(pipe, "{}", command)
            .map_err(|e| format!("Failed to send command to {}: {}", self.label(), e))?;
        pipe.flush()
            .map_err(|e| format!("Failed to flush command to {}: {}", self.label(), e))?;

        let mut response = String::new();
        pipe.read_to_string(&mut response)
            .map_err(|e| format!("Failed to read response from {}: {}", self.label(), e))?;
        Ok(response.trim().to_string())
    }

    pub fn send_ok(self, command: &str) -> Result<(), String> {
        let response = self.send_command(command)?;
        if response == "ok" {
            Ok(())
        } else {
            Err(response)
        }
    }
}

/// Точка входа фонового демона. Вызывается в самом начале `main()` до
/// разбора CLI-аргументов, если процесс запущен с нашей env-меткой.
pub fn run_daemon_from_env() -> Option<i32> {
    let role = std::env::var(DAEMON_ROLE_ENV).ok()?;

    let code = match role.as_str() {
        "main" => run_main_daemon(),
        "idle" => {
            let timeout_ms = match std::env::var(DAEMON_IDLE_MS_ENV)
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
            {
                Some(value) => value,
                None => {
                    eprintln!("✗ Invalid {} value", DAEMON_IDLE_MS_ENV);
                    return Some(1);
                }
            };
            if let Err(e) = run_idle_daemon(Duration::from_millis(timeout_ms)) {
                eprintln!("✗ Error in idle daemon: {}", e);
                1
            } else {
                0
            }
        }
        other => {
            eprintln!("✗ Unknown daemon role '{}'", other);
            1
        }
    };

    Some(code)
}

fn run_idle_daemon(timeout: Duration) -> Result<(), String> {
    let controller = controller::KeyboardController::new()
        .map_err(|e| format!("WMI initialization failed: {:?}", e))?;
    idle::run_daemon(timeout, idle::MAX_BRIGHTNESS, |level| {
        controller
            .set_brightness(level)
            .map_err(|e| format!("{:?}", e))
    })
}

fn cleanup_main_daemon() {
    let _ = fs::remove_file(Daemon::Main.pid_file());
}

pub fn run_main_daemon() -> ! {
    // Сначала поднимаем pipe: клиент сможет подключиться и поставить команду
    // в очередь, пока WMI-контроллер ещё инициализируется.
    let rx = match start_pipe_server() {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("✗ {}", e);
            cleanup_main_daemon();
            std::process::exit(1);
        }
    };

    let controller = match controller::KeyboardController::new() {
        Ok(controller) => controller,
        Err(e) => {
            eprintln!("✗ WMI initialization failed: {:?}", e);
            cleanup_main_daemon();
            std::process::exit(1);
        }
    };
    let kb = super::KeyboardController { controller };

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
                        if let Err(e) = kb.controller.set_color(color.0, color.1, color.2) {
                            eprintln!("✗ Error writing LED: {:?}", e);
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

    cleanup_main_daemon();
    std::process::exit(0);
}

fn start_pipe_server() -> Result<Receiver<PendingRequest>, String> {
    start_pipe_server_on(PIPE_NAME)
}

fn start_pipe_server_on(pipe_name: &str) -> Result<Receiver<PendingRequest>, String> {
    let first_pipe = create_pipe_file(pipe_name, true)?;
    let pipe_name = pipe_name.to_string();
    let (tx, rx) = mpsc::channel::<PendingRequest>();

    thread::spawn(move || {
        let mut next_pipe = Some(first_pipe);
        loop {
            let pipe = match next_pipe.take() {
                Some(pipe) => pipe,
                None => match create_pipe_file(&pipe_name, false) {
                    Ok(pipe) => pipe,
                    Err(_) => break,
                },
            };

            if connect_pipe_client(&pipe) {
                let tx = tx.clone();
                thread::spawn(move || handle_pipe_client(pipe, tx));
            }
        }
    });

    Ok(rx)
}

fn handle_pipe_client(pipe: File, tx: Sender<PendingRequest>) {
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }

    match Request::parse(line.trim()) {
        Ok(Request::Stop) => {
            // Сначала отвечаем, потом будим главный цикл: он может сразу
            // завершить процесс, не успев отправить ответ.
            let _ = reader.get_mut().write_all(b"ok\n");
            let _ = reader.get_mut().flush();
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
                let _ = reader.get_mut().write_all(b"error: daemon is stopping\n");
                let _ = reader.get_mut().flush();
                return;
            }

            let response = match reply_rx.recv() {
                Ok(Ok(())) => "ok\n".to_string(),
                Ok(Err(e)) => format!("error: {}\n", e),
                Err(_) => "error: daemon stopped\n".to_string(),
            };
            let _ = reader.get_mut().write_all(response.as_bytes());
            let _ = reader.get_mut().flush();
        }
        Err(e) => {
            let response = format!("error: {}\n", e);
            let _ = reader.get_mut().write_all(response.as_bytes());
            let _ = reader.get_mut().flush();
        }
    }
}

fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

struct PipeSecurity {
    attrs: SECURITY_ATTRIBUTES,
    descriptor: PSECURITY_DESCRIPTOR,
}

impl PipeSecurity {
    fn new() -> Result<Self, String> {
        let sddl = to_wide(PIPE_SDDL);
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();

        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!(
                "Failed to build pipe security descriptor: {}",
                std::io::Error::last_os_error()
            ));
        }

        Ok(Self {
            attrs: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            },
            descriptor,
        })
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(self.descriptor);
        }
    }
}

fn create_pipe_file(pipe_name: &str, first: bool) -> Result<File, String> {
    let name = to_wide(pipe_name);
    let security = PipeSecurity::new()?;

    let open_mode = PIPE_ACCESS_DUPLEX
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            &security.attrs,
        )
    };

    if handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "Failed to create pipe {}: {}",
            pipe_name,
            std::io::Error::last_os_error()
        ));
    }

    Ok(unsafe { File::from_raw_handle(handle as RawHandle) })
}

fn connect_pipe_client(pipe: &File) -> bool {
    let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
    if connected != 0 {
        return true;
    }

    std::io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32)
}

fn open_client_pipe() -> Result<File, String> {
    open_pipe_client_on(PIPE_NAME)
}

fn open_pipe_client_on(pipe_name: &str) -> Result<File, String> {
    let name = to_wide(pipe_name);
    let deadline = Instant::now() + Duration::from_secs(2);

    loop {
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };

        if handle != INVALID_HANDLE_VALUE {
            return Ok(unsafe { File::from_raw_handle(handle as RawHandle) });
        }

        let error = std::io::Error::last_os_error();
        if Instant::now() >= deadline {
            return Err(error.to_string());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn is_service_alive(pid_file: &Path) -> bool {
    if let Ok(pid_str) = fs::read_to_string(pid_file) {
        if let Ok(pid) = pid_str.trim().parse::<u32>() {
            if is_process_running(pid) {
                return true;
            }
        }
    }
    let _ = fs::remove_file(pid_file);
    false
}

fn is_process_running(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {}", pid)])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
        .unwrap_or(false)
}

fn spawn_at(envs: &[(&str, String)], pid_file: &Path, label: &str) -> Result<(), String> {
    if is_service_alive(pid_file) {
        return Err(format!("{} already running", label));
    }

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;

    let mut command = Command::new(current_exe);
    command
        .env_remove(DAEMON_ROLE_ENV)
        .env_remove(DAEMON_IDLE_MS_ENV);
    for (key, value) in envs {
        command.env(key, value);
    }

    let child = command
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn: {}", e))?;

    let pid = child.id();
    fs::write(pid_file, pid.to_string()).map_err(|e| format!("Failed to write PID: {}", e))?;

    println!("✓ {} started (PID: {})", label, pid);
    Ok(())
}

fn stop_service(pid_file: &Path, label: &str) -> Result<bool, String> {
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

    // Процесс уже мёртв — просто чистим PID-файл.
    if !is_process_running(pid) {
        let _ = fs::remove_file(pid_file);
        return Ok(false);
    }

    let status = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Failed to kill {} (PID {}): {}", label, pid, e))?;

    if !status.success() {
        return Err(format!("Failed to stop {} (PID {})", label, pid));
    }

    let _ = fs::remove_file(pid_file);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platforms::commands::EffectMode;
    use std::process::Stdio;

    fn test_pipe_name(name: &str) -> String {
        format!(r"\\.\pipe\clevo_ctl_test_{}_{}", std::process::id(), name)
    }

    #[test]
    fn pipe_roundtrip_sends_command_and_waits_for_result() {
        let pipe_name = test_pipe_name("roundtrip");
        let rx = start_pipe_server_on(&pipe_name).unwrap();

        let mut client = open_pipe_client_on(&pipe_name).unwrap();
        writeln!(client, "breath 1 2 3").unwrap();
        client.flush().unwrap();

        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            pending.request,
            Request::SetMode(EffectMode::Breath { r: 1, g: 2, b: 3 })
        );
        pending.reply.unwrap().send(Ok(())).unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert_eq!(response.trim(), "ok");
    }

    #[test]
    fn pipe_receives_command_error() {
        let pipe_name = test_pipe_name("command-error");
        let rx = start_pipe_server_on(&pipe_name).unwrap();

        let mut client = open_pipe_client_on(&pipe_name).unwrap();
        writeln!(client, "color 1 2 3").unwrap();
        client.flush().unwrap();

        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        pending
            .reply
            .unwrap()
            .send(Err("WMI write failed".to_string()))
            .unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert_eq!(response.trim(), "error: WMI write failed");
    }

    #[test]
    fn pipe_stop_replies_immediately_without_result_channel() {
        let pipe_name = test_pipe_name("stop");
        let rx = start_pipe_server_on(&pipe_name).unwrap();

        let mut client = open_pipe_client_on(&pipe_name).unwrap();
        writeln!(client, "stop").unwrap();
        client.flush().unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert_eq!(response.trim(), "ok");

        let pending = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(pending.request, Request::Stop);
        assert!(pending.reply.is_none());
    }

    #[test]
    fn pipe_rejects_unknown_command() {
        let pipe_name = test_pipe_name("bad-command");
        let rx = start_pipe_server_on(&pipe_name).unwrap();

        let mut client = open_pipe_client_on(&pipe_name).unwrap();
        writeln!(client, "not-a-command").unwrap();
        client.flush().unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        assert!(response.trim().starts_with("error:"));
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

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
        assert!(!is_service_alive(&path));
        assert_eq!(stop_service(&path, "Test"), Ok(false));
    }

    #[test]
    fn corrupt_pid_file_is_cleaned_up() {
        let path = temp_pid_file("corrupt");

        fs::write(&path, "not-a-pid").unwrap();
        assert!(!is_service_alive(&path));
        assert!(
            !path.exists(),
            "is_service_alive should remove a corrupt file"
        );

        fs::write(&path, "not-a-pid").unwrap();
        assert_eq!(
            stop_service(&path, "Test"),
            Err("Invalid PID file".to_string())
        );
        assert!(!path.exists(), "stop_service should remove a corrupt file");
    }

    #[test]
    fn dead_process_is_not_running_and_cleaned_up() {
        let path = temp_pid_file("dead");

        // Гарантированно мёртвый PID: запускаем процесс и дожидаемся его завершения.
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let dead_pid = child.id();
        child.wait().unwrap();

        write_pid(&path, dead_pid);
        assert!(!is_service_alive(&path));
        assert!(!path.exists());

        write_pid(&path, dead_pid);
        assert_eq!(stop_service(&path, "Test"), Ok(false));
        assert!(
            !path.exists(),
            "stop_service should remove a stale PID file"
        );
    }

    #[test]
    fn current_process_is_running() {
        let path = temp_pid_file("alive");
        write_pid(&path, std::process::id());

        assert!(is_process_running(std::process::id()));
        assert!(is_service_alive(&path));
        assert!(path.exists(), "live PID file must not be removed");

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn spawn_refuses_when_already_running() {
        let path = temp_pid_file("spawn-busy");
        write_pid(&path, std::process::id());

        let result = spawn_at(&[], &path, "Test");
        assert_eq!(result, Err("Test already running".to_string()));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn stop_terminates_live_process() {
        let path = temp_pid_file("stop");

        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        write_pid(&path, child.id());

        assert_eq!(stop_service(&path, "Test"), Ok(true));
        assert!(!path.exists());

        let status = child.wait().unwrap();
        assert!(!status.success(), "ping should be killed by taskkill");
    }

    #[test]
    fn main_daemon_keeps_legacy_pid_file_name() {
        assert_eq!(
            Daemon::Main.pid_file(),
            std::env::temp_dir().join("clevo_ctl.pid")
        );
        assert_eq!(
            Daemon::Idle.pid_file(),
            std::env::temp_dir().join("clevo-ctl-idle.pid")
        );
        assert_eq!(Daemon::Main.label(), "Daemon");
        assert_eq!(Daemon::Idle.label(), "Idle daemon");
    }
}
