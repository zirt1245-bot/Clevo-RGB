use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use nix::unistd::{fork, setsid, ForkResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Main,
    Idle,
}
impl Daemon {
    // путь к pid
    fn pid_file(self) -> PathBuf {
        let name = match self {
            Daemon::Main => "clevo_rgb.pid",
            Daemon::Idle => "clevo-rgb-idle.pid",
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
        is_pid_alive(&self.pid_file())
    }

    pub fn spawn<F>(self, worker: F) -> Result<(), String>
    where
        F: FnOnce(),
    {
        spawn_at(&self.pid_file(), self.label(), worker)
    }

    // Ok(true) — процесс остановлен, Ok(false) — демон не был запущен.
    pub fn stop(self) -> Result<bool, String> {
        let stopped = try_stop(&self.pid_file(), self.label())?;
        if stopped {
            println!("✓ {} stopped", self.label());
        }
        Ok(stopped)
    }
}

// Проверяет, жив ли процесс по PID. Если файл остался от мёртвого процесса — удаляет его.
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
    fn main_daemon_keeps_legacy_pid_file_name() {
        assert_eq!(
            Daemon::Main.pid_file(),
            std::env::temp_dir().join("clevo_rgb.pid")
        );
        assert_eq!(
            Daemon::Idle.pid_file(),
            std::env::temp_dir().join("clevo-rgb-idle.pid")
        );
    }
}
