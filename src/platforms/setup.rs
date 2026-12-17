#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::Command;

#[cfg(target_os = "linux")]
const BIN_PATH: &str = "/usr/local/bin/Clevo-RGB";
#[cfg(target_os = "linux")]
const STATE_FILE: &str = "/var/lib/clevo-rgb-color";
#[cfg(target_os = "linux")]
const INTENSITY_FILE: &str =
    "/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity";
#[cfg(target_os = "linux")]
const SERVICE_PATH: &str = "/etc/systemd/system/tuxedo-keyboard-restore.service";
#[cfg(target_os = "linux")]
const UDEV_RULE_PATH: &str = "/etc/udev/rules.d/99-tuxedo-keyboard.rules";

#[cfg(target_os = "linux")]
const SERVICE_CONTENT: &str = r#"[Unit]
Description=Restore tuxedo_keyboard RGB color on boot
After=systemd-modules-load.service

[Service]
Type=oneshot
ExecStart=/usr/local/bin/Clevo-RGB restore

[Install]
WantedBy=multi-user.target
"#;

#[cfg(target_os = "linux")]
const UDEV_RULE_CONTENT: &str = r#"ACTION=="add", SUBSYSTEM=="leds", KERNEL=="rgb:kbd_backlight", RUN+="/bin/sh -c 'chgrp wheel /sys$devpath/multi_intensity /sys$devpath/brightness && chmod 664 /sys$devpath/multi_intensity /sys$devpath/brightness'"
"#;

pub fn install() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        check_root()?;

        println!("1. Installing binary to {}...", BIN_PATH);
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Failed to get current binary path: {}", e))?;

        // Копируем, только если запускаем не из /usr/local/bin/Clevo-RGB
        if current_exe != Path::new(BIN_PATH) {
            fs::copy(&current_exe, BIN_PATH)
                .map_err(|e| format!("Failed to copy binary to {}: {}", BIN_PATH, e))?;
            fs::set_permissions(BIN_PATH, fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("Failed to set binary permissions: {}", e))?;
        }

        println!("2. Configuring state file and permissions...");
        if !Path::new(STATE_FILE).exists() {
            fs::write(STATE_FILE, "")
                .map_err(|e| format!("Failed to create {}: {}", STATE_FILE, e))?;
        }

        run_cmd("chgrp", &["wheel", STATE_FILE])?;
        fs::set_permissions(STATE_FILE, fs::Permissions::from_mode(0o664))
            .map_err(|e| format!("Failed to set permissions on {}: {}", STATE_FILE, e))?;

        // Если файл состояния пуст, записываем текущий цвет из /sys
        let is_empty = fs::metadata(STATE_FILE)
            .map(|m| m.len() == 0)
            .unwrap_or(true);
        if is_empty && Path::new(INTENSITY_FILE).exists() {
            if let Ok(current_color) = fs::read_to_string(INTENSITY_FILE) {
                let _ = fs::write(STATE_FILE, current_color);
            }
        }

        println!("3. Configuring systemd service and udev rules...");
        fs::write(SERVICE_PATH, SERVICE_CONTENT)
            .map_err(|e| format!("Failed to write systemd service: {}", e))?;

        run_cmd("systemctl", &["daemon-reload"])?;
        run_cmd("systemctl", &["enable", "tuxedo-keyboard-restore.service"])?;

        fs::write(UDEV_RULE_PATH, UDEV_RULE_CONTENT)
            .map_err(|e| format!("Failed to write udev rule: {}", e))?;

        run_cmd("udevadm", &["control", "--reload-rules"])?;
        run_cmd("udevadm", &["trigger", "--subsystem-match=leds"])?;

        println!("✓ Clevo-RGB installation completed successfully!");
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        println!("in developened")
    }
}

pub fn uninstall() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        check_root()?;

        println!("1. Disabling and removing systemd service...");
        let _ = Command::new("systemctl")
            .args(["disable", "--now", "tuxedo-keyboard-restore.service"])
            .status();

        let _ = fs::remove_file(SERVICE_PATH);
        let _ = run_cmd("systemctl", &["daemon-reload"]);

        println!("2. Removing installed files and udev rule...");
        let _ = fs::remove_file(STATE_FILE);
        let _ = fs::remove_file(UDEV_RULE_PATH);
        let _ = fs::remove_file(BIN_PATH);

        let _ = run_cmd("udevadm", &["control", "--reload-rules"]);
        let _ = run_cmd("udevadm", &["trigger", "--subsystem-match=leds"]);

        println!("✓ Clevo-RGB uninstallation completed successfully!");
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        println!("in developened")
    }
}

#[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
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
