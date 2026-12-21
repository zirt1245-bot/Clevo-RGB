use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DETACHED_PROCESS: u32 = 0x00000008;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Main,
}

impl Daemon {
    fn pid_file(self) -> PathBuf {
        std::env::temp_dir().join("clevo_rgb.pid")
    }

    fn label(self) -> &'static str {
        "Daemon"
    }

    pub fn is_running(self) -> bool {
        is_service_alive(&self.pid_file())
    }

    pub fn spawn(self, extra_args: &[String]) -> Result<(), String> {
        spawn_at(extra_args, &self.pid_file(), self.label())
    }

    pub fn stop(self) -> Result<(), String> {
        stop_service(&self.pid_file(), self.label())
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

fn spawn_at(extra_args: &[String], pid_file: &Path, label: &str) -> Result<(), String> {
    if is_service_alive(pid_file) {
        return Err(format!("{} already running", label));
    }

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;

    let child = Command::new(current_exe)
        .arg("internal-daemon")
        .args(extra_args)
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

fn stop_service(pid_file: &Path, label: &str) -> Result<(), String> {
    if !pid_file.exists() {
        return Err(format!("No {} running", label));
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

    let status = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Failed to kill {} (PID {}): {}", label, pid, e))?;

    if !status.success() {
        return Err(format!("Failed to stop {} (PID {})", label, pid));
    }

    let _ = fs::remove_file(pid_file);
    println!("✓ {} stopped", label);
    Ok(())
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
        assert!(!is_service_alive(&path));
        assert_eq!(
            stop_service(&path, "Test"),
            Err("No Test running".to_string())
        );
    }

    #[test]
    fn corrupt_pid_file_is_cleaned_up() {
        let path = temp_pid_file("corrupt");

        fs::write(&path, "not-a-pid").unwrap();
        assert!(!is_service_alive(&path));
        assert!(!path.exists(), "is_service_alive should remove a corrupt file");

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
        assert_eq!(
            stop_service(&path, "Test"),
            Err(format!("Failed to stop Test (PID {})", dead_pid))
        );
        let _ = fs::remove_file(&path);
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

        assert_eq!(stop_service(&path, "Test"), Ok(()));
        assert!(!path.exists());

        let status = child.wait().unwrap();
        assert!(!status.success(), "ping should be killed by taskkill");
    }

    #[test]
    fn main_daemon_keeps_legacy_pid_file_name() {
        assert_eq!(
            Daemon::Main.pid_file(),
            std::env::temp_dir().join("clevo_rgb.pid")
        );
        assert_eq!(Daemon::Main.label(), "Daemon");
    }
}
