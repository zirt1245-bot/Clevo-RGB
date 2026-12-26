use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const BIN_PATH: &str = "/usr/local/bin/Clevo-RGB";
const STATE_FILE: &str = "/var/lib/clevo-rgb-color";

const INTENSITY_FILE: &str =
    "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity";
const SERVICE_PATH: &str = "/etc/systemd/system/tuxedo-keyboard-restore.service";

const SERVICE_CONTENT: &str = include_str!("tuxedo-keyboard-restore.service");

pub fn install() -> Result<(), String> {
    check_root()?;

    println!("1. Installing binary to {}...", BIN_PATH);
    install_binary()?;

    println!("2. Preparing color state file...");
    prepare_state_file()?;

    println!("3. Configuring systemd restore service...");
    install_restore_service()?;

    println!("✓ Clevo-RGB installation completed successfully!");
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    check_root()?;

    println!("1. Disabling and removing systemd restore service...");
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "tuxedo-keyboard-restore.service"])
        .status();

    let _ = fs::remove_file(SERVICE_PATH);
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
    fs::write(SERVICE_PATH, SERVICE_CONTENT)
        .map_err(|e| format!("Failed to write systemd service: {}", e))?;

    run_cmd("systemctl", &["daemon-reload"])?;
    run_cmd("systemctl", &["enable", "tuxedo-keyboard-restore.service"])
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
