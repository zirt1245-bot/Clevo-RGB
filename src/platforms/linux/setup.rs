use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const BIN_PATH: &str = "/usr/local/bin/Clevo-RGB";
const STATE_FILE: &str = "/var/lib/clevo-rgb-color";

const INTENSITY_FILE: &str =
    "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity";
const RESTORE_SERVICE_PATH: &str = "/etc/systemd/system/tuxedo-keyboard-restore.service";
const SOCKET_PATH: &str = "/etc/systemd/system/clevo-rgb.socket";
const MAIN_SERVICE_PATH: &str = "/etc/systemd/system/clevo-rgb.service";

const RESTORE_SERVICE_CONTENT: &str = include_str!("tuxedo-keyboard-restore.service");
const SOCKET_CONTENT: &str = include_str!("clevo-rgb.socket");
const MAIN_SERVICE_CONTENT: &str = include_str!("clevo-rgb.service");

pub fn install() -> Result<(), String> {
    check_root()?;

    println!("1. Installing binary to {}...", BIN_PATH);
    install_binary()?;

    println!("2. Preparing color state file...");
    prepare_state_file()?;

    println!("3. Configuring systemd restore service...");
    install_restore_service()?;

    println!("4. Configuring systemd socket activation...");
    install_control_units()?;

    println!("✓ Clevo-RGB installation completed successfully!");
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    check_root()?;

    println!("1. Disabling and removing systemd units...");
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "clevo-rgb.socket"])
        .status();
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "clevo-rgb.service"])
        .status();
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "tuxedo-keyboard-restore.service"])
        .status();

    let _ = fs::remove_file(SOCKET_PATH);
    let _ = fs::remove_file(MAIN_SERVICE_PATH);
    let _ = fs::remove_file(RESTORE_SERVICE_PATH);
    let _ = run_cmd("systemctl", &["daemon-reload"]);

    println!("2. Removing installed files...");
    let _ = fs::remove_file(STATE_FILE);
    let _ = fs::remove_file(BIN_PATH);

    println!("✓ Clevo-RGB uninstallation completed successfully!");
    Ok(())
}

fn install_binary() -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to get current binary path: {}", e))?;

    // Копируем, только если запускаем не из /usr/local/bin/Clevo-RGB
    if current_exe != Path::new(BIN_PATH) {
        fs::copy(&current_exe, BIN_PATH)
            .map_err(|e| format!("Failed to copy binary to {}: {}", BIN_PATH, e))?;
        fs::set_permissions(BIN_PATH, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed to set binary permissions: {}", e))?;
    }

    Ok(())
}

fn prepare_state_file() -> Result<(), String> {
    let path = Path::new(STATE_FILE);

    // Если файл уже содержит сохранённый цвет, не перезаписываем его.
    if path.exists()
        && fs::metadata(path)
            .map(|metadata| metadata.len() > 0)
            .unwrap_or(false)
    {
        return Ok(());
    }

    let initial_color = fs::read_to_string(INTENSITY_FILE).unwrap_or_default();
    fs::write(path, initial_color).map_err(|e| format!("Failed to write {}: {}", STATE_FILE, e))
}

fn install_restore_service() -> Result<(), String> {
    fs::write(RESTORE_SERVICE_PATH, RESTORE_SERVICE_CONTENT)
        .map_err(|e| format!("Failed to write systemd service: {}", e))?;

    run_cmd("systemctl", &["daemon-reload"])?;
    run_cmd("systemctl", &["enable", "tuxedo-keyboard-restore.service"])
}

fn install_control_units() -> Result<(), String> {
    fs::write(SOCKET_PATH, SOCKET_CONTENT)
        .map_err(|e| format!("Failed to write systemd socket: {}", e))?;
    fs::write(MAIN_SERVICE_PATH, MAIN_SERVICE_CONTENT)
        .map_err(|e| format!("Failed to write systemd service: {}", e))?;

    run_cmd("systemctl", &["daemon-reload"])?;
    run_cmd("systemctl", &["enable", "--now", "clevo-rgb.socket"])
}

fn check_root() -> Result<(), String> {
    let status = Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| format!("Failed to check user ID: {}", e))?;

    let uid = String::from_utf8_lossy(&status.stdout).trim().to_string();
    if uid != "0" {
        return Err(
            "Root privileges required. Please run with sudo: sudo ./Clevo-RGB install".into(),
        );
    }
    Ok(())
}

fn run_cmd(cmd: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(cmd)
        .args(args)
        .status()
        .map_err(|e| format!("Failed to execute {} {:?}: {}", cmd, args, e))?;

    if !status.success() {
        return Err(format!(
            "Command `{} {:?}` failed with status {}",
            cmd, args, status
        ));
    }
    Ok(())
}
