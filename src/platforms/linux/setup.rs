use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use super::module::DEVICE;
use super::{BRIGHTNESS_FILE, STATE_FILE};

const BIN_PATH: &str = "/usr/local/bin/Clevo-ctl";
const MODULE_NAME: &str = "clevo_ctl_module";
const MODULES_LOAD_PATH: &str = "/etc/modules-load.d/clevo-ctl.conf";

const RESTORE_SERVICE_PATH: &str = "/etc/systemd/system/clevo-keyboard-restore.service";
const LEGACY_RESTORE_SERVICE_PATH: &str = "/etc/systemd/system/tuxedo-keyboard-restore.service";
const SOCKET_PATH: &str = "/etc/systemd/system/clevo-ctl.socket";
const MAIN_SERVICE_PATH: &str = "/etc/systemd/system/clevo-ctl.service";

const RESTORE_SERVICE_CONTENT: &str = include_str!("clevo-keyboard-restore.service");
const SOCKET_CONTENT: &str = include_str!("clevo-ctl.socket");
const MAIN_SERVICE_CONTENT: &str = include_str!("clevo-ctl.service");

pub fn install() -> Result<(), String> {
    check_root()?;

    println!("1. Installing binary to {}...", BIN_PATH);
    install_binary()?;

    println!("2. Preparing color state file...");
    prepare_state_file()?;

    println!("3. Configuring kernel module autoload...");
    install_module_autoload()?;

    println!("4. Configuring systemd restore service...");
    install_restore_service()?;

    println!("5. Configuring systemd socket activation...");
    install_control_units()?;

    println!("✓ Clevo-ctl installation completed successfully!");
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    check_root()?;

    println!("1. Disabling and removing systemd units...");
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "clevo-ctl.socket"])
        .status();
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "clevo-ctl.service"])
        .status();
    for service in [
        "clevo-keyboard-restore.service",
        "tuxedo-keyboard-restore.service",
    ] {
        let _ = Command::new("systemctl")
            .args(["disable", "--now", service])
            .status();
    }

    let _ = fs::remove_file(SOCKET_PATH);
    let _ = fs::remove_file(MAIN_SERVICE_PATH);
    let _ = fs::remove_file(RESTORE_SERVICE_PATH);
    let _ = fs::remove_file(LEGACY_RESTORE_SERVICE_PATH);
    let _ = run_cmd("systemctl", &["daemon-reload"]);

    println!("2. Removing installed files...");
    let _ = fs::remove_file(MODULES_LOAD_PATH);
    let _ = fs::remove_file(STATE_FILE);
    let _ = fs::remove_file(BRIGHTNESS_FILE);
    let _ = fs::remove_file(BIN_PATH);

    println!("✓ Clevo-ctl uninstallation completed successfully!");
    Ok(())
}

fn install_binary() -> Result<(), String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to get current binary path: {}", e))?;

    // Копируем, только если запускаем не из /usr/local/bin/Clevo-ctl
    if current_exe != Path::new(BIN_PATH) {
        fs::copy(&current_exe, BIN_PATH)
            .map_err(|e| format!("Failed to copy binary to {}: {}", BIN_PATH, e))?;
        fs::set_permissions(BIN_PATH, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed to set binary permissions: {}", e))?;
    }

    Ok(())
}

fn prepare_state_file() -> Result<(), String> {
    let color_path = Path::new(STATE_FILE);
    let has_saved_color = color_path
        .metadata()
        .map(|metadata| metadata.len() > 0)
        .unwrap_or(false);

    if !has_saved_color {
        fs::write(color_path, "255 255 255")
            .map_err(|e| format!("Failed to write {}: {}", STATE_FILE, e))?;
    }

    let brightness_path = Path::new(BRIGHTNESS_FILE);
    let has_saved_brightness = brightness_path
        .metadata()
        .map(|metadata| metadata.len() > 0)
        .unwrap_or(false);

    if !has_saved_brightness {
        fs::write(brightness_path, "255")
            .map_err(|e| format!("Failed to write {}: {}", BRIGHTNESS_FILE, e))?;
    }

    Ok(())
}

fn install_module_autoload() -> Result<(), String> {
    fs::create_dir_all("/etc/modules-load.d")
        .map_err(|e| format!("Failed to create /etc/modules-load.d: {}", e))?;
    fs::write(MODULES_LOAD_PATH, format!("{}\n", MODULE_NAME))
        .map_err(|e| format!("Failed to write {}: {}", MODULES_LOAD_PATH, e))?;

    ensure_module_loaded()
}

fn ensure_module_loaded() -> Result<(), String> {
    if Path::new(DEVICE).exists() {
        return Ok(());
    }

    let status = Command::new("modprobe")
        .arg(MODULE_NAME)
        .status()
        .map_err(|e| format!("Failed to run modprobe {}: {}", MODULE_NAME, e))?;

    if !status.success() {
        return Err(format!(
            "Failed to load kernel module {}. Make sure it is installed via DKMS (check `dkms status`).",
            MODULE_NAME
        ));
    }

    if !Path::new(DEVICE).exists() {
        return Err(format!(
            "Kernel module {} loaded, but {} was not created. Check `dmesg`.",
            MODULE_NAME, DEVICE
        ));
    }

    Ok(())
}

fn install_restore_service() -> Result<(), String> {
    // Remove the legacy unit left by older versions of the installer.
    let _ = Command::new("systemctl")
        .args(["disable", "--now", "tuxedo-keyboard-restore.service"])
        .status();
    let _ = fs::remove_file(LEGACY_RESTORE_SERVICE_PATH);

    fs::write(RESTORE_SERVICE_PATH, RESTORE_SERVICE_CONTENT)
        .map_err(|e| format!("Failed to write systemd service: {}", e))?;

    run_cmd("systemctl", &["daemon-reload"])?;
    run_cmd("systemctl", &["enable", "clevo-keyboard-restore.service"])
}

fn install_control_units() -> Result<(), String> {
    fs::write(SOCKET_PATH, SOCKET_CONTENT)
        .map_err(|e| format!("Failed to write systemd socket: {}", e))?;
    fs::write(MAIN_SERVICE_PATH, MAIN_SERVICE_CONTENT)
        .map_err(|e| format!("Failed to write systemd service: {}", e))?;

    run_cmd("systemctl", &["daemon-reload"])?;
    run_cmd("systemctl", &["enable", "--now", "clevo-ctl.socket"])
}

fn check_root() -> Result<(), String> {
    let status = Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| format!("Failed to check user ID: {}", e))?;

    let uid = String::from_utf8_lossy(&status.stdout).trim().to_string();
    if uid != "0" {
        return Err(
            "Root privileges required. Please run with sudo: sudo ./Clevo-ctl install".into(),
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
