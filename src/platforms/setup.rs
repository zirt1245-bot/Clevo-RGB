#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::Command;

#[cfg(target_os = "windows")]
use std::fs;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::process::{Command, Stdio};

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

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;
#[cfg(target_os = "windows")]
const TASK_NAME: &str = "Clevo-RGB Restore";
#[cfg(target_os = "windows")]
const ENV_REG_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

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
        use super::windows::data_dir;

        check_admin_windows()?;

        println!("1. Installing binary...");
        let install_dir = windows_install_dir();
        let installed_exe = install_dir.join("Clevo-RGB.exe");
        let current_exe = std::env::current_exe()
            .map_err(|e| format!("Failed to get current binary path: {}", e))?;

        fs::create_dir_all(&install_dir)
            .map_err(|e| format!("Failed to create {}: {}", install_dir.display(), e))?;
        if !same_path(&current_exe, &installed_exe) {
            fs::copy(&current_exe, &installed_exe).map_err(|e| {
                format!(
                    "Failed to copy binary to {}: {}",
                    installed_exe.display(),
                    e
                )
            })?;
        }
        println!("   Installed to {}", installed_exe.display());

        println!("2. Configuring state directory and hidden restore launcher...");
        let data_dir = data_dir();
        fs::create_dir_all(&data_dir)
            .map_err(|e| format!("Failed to create {}: {}", data_dir.display(), e))?;

        let launcher_path = data_dir.join("restore.vbs");
        let launcher = format!(
            "Set sh = CreateObject(\"WScript.Shell\")\r\nsh.Run Chr(34) & \"{}\" & Chr(34) & \" restore\", 0, False\r\n",
            installed_exe.display()
        );
        fs::write(&launcher_path, launcher)
            .map_err(|e| format!("Failed to write {}: {}", launcher_path.display(), e))?;

        let state_path = super::windows::state_file_path();
        if state_path.exists() {
            println!("   Existing color state kept: {}", state_path.display());
        } else {
            println!("   Color state will be saved on the first color change.");
        }

        println!("3. Adding {} to system PATH...", install_dir.display());
        modify_system_path(&install_dir, true)?;

        println!(
            "4. Creating scheduled task '{}' (at logon, highest privileges)...",
            TASK_NAME
        );
        let task_action = format!("wscript.exe //B //Nologo \"{}\"", launcher_path.display());
        run_windows_command(
            "schtasks.exe",
            &[
                "/Create",
                "/TN",
                TASK_NAME,
                "/TR",
                &task_action,
                "/SC",
                "ONLOGON",
                "/RL",
                "HIGHEST",
                "/F",
            ],
        )?;

        println!("✓ Clevo-RGB installation completed successfully!");
        Ok(())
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
        use super::windows::data_dir;

        check_admin_windows()?;

        println!("1. Removing scheduled task '{}'...", TASK_NAME);
        let output = Command::new("schtasks.exe")
            .args(["/Delete", "/TN", TASK_NAME, "/F"])
            .output()
            .map_err(|e| format!("Failed to run schtasks.exe: {}", e))?;
        if output.status.success() {
            println!("   Task removed.");
        } else {
            println!("   Task not found (skipped).");
        }

        println!("2. Removing install directory from system PATH...");
        let install_dir = windows_install_dir();
        modify_system_path(&install_dir, false)?;

        println!("3. Removing state directory...");
        let data_dir = data_dir();
        if data_dir.exists() {
            fs::remove_dir_all(&data_dir)
                .map_err(|e| format!("Failed to remove {}: {}", data_dir.display(), e))?;
        }

        println!("4. Removing installed binary...");
        let installed_exe = install_dir.join("Clevo-RGB.exe");
        if !install_dir.exists() {
            println!("   Install directory not found (skipped).");
        } else {
            let current_exe = std::env::current_exe()
                .map_err(|e| format!("Failed to get current binary path: {}", e))?;
            if same_path(&current_exe, &installed_exe) {
                // Windows не даёт удалить запущенный exe — откладываем очистку до выхода процесса.
                // raw_arg нужен, чтобы cmd получил кавычки путей как есть (MSVC-экранирование
                // бэкслэшами cmd.exe не понимает).
                let script = format!(
                    "/S /C \"ping 127.0.0.1 -n 4 > nul & del /F /Q \"{}\" & rmdir /S /Q \"{}\"\"",
                    installed_exe.display(),
                    install_dir.display()
                );
                Command::new("cmd.exe")
                    .raw_arg(script)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .map_err(|e| format!("Failed to schedule binary removal: {}", e))?;
                println!("   Installed binary will be removed after this process exits.");
            } else {
                fs::remove_dir_all(&install_dir)
                    .map_err(|e| format!("Failed to remove {}: {}", install_dir.display(), e))?;
                println!("   Removed {}.", install_dir.display());
            }
        }

        println!("✓ Clevo-RGB uninstallation completed successfully!");
        Ok(())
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

#[cfg(target_os = "windows")]
fn check_admin_windows() -> Result<(), String> {
    use windows::Win32::UI::Shell::IsUserAnAdmin;

    if unsafe { IsUserAnAdmin() }.as_bool() {
        Ok(())
    } else {
        Err(
            "Administrator privileges required. Please run from an elevated terminal (Run as administrator)."
                .into(),
        )
    }
}

#[cfg(target_os = "windows")]
fn windows_install_dir() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("Clevo-RGB")
}

#[cfg(target_os = "windows")]
fn same_path(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca
            .to_string_lossy()
            .eq_ignore_ascii_case(&cb.to_string_lossy());
    }
    a == b
}

#[cfg(target_os = "windows")]
fn run_windows_command(cmd: &str, args: &[&str]) -> Result<(), String> {
    let output = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to execute {} {:?}: {}", cmd, args, e))?;

    if !output.status.success() {
        return Err(format!(
            "Command `{} {:?}` failed with status {}",
            cmd, args, output.status
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(target_os = "windows")]
fn read_system_path(
) -> Result<(String, windows::Win32::System::Registry::REG_VALUE_TYPE), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::*;

    let key_name = wide_null(ENV_REG_KEY);
    let value_name = wide_null("Path");

    unsafe {
        let mut hkey = HKEY::default();
        let err = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key_name.as_ptr()),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut hkey,
        );
        if err != ERROR_SUCCESS {
            return Err(format!(
                "Failed to open system environment registry key: {:?}",
                err
            ));
        }

        let mut value_type = REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        let err = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        );
        if err != ERROR_SUCCESS {
            let _ = RegCloseKey(hkey);
            return Err(format!(
                "Failed to query system PATH size: {:?}",
                err
            ));
        }

        let mut buf = vec![0u16; (size as usize + 1) / 2];
        let err = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        if err != ERROR_SUCCESS {
            return Err(format!("Failed to read system PATH: {:?}", err));
        }

        let len = (size as usize / 2).min(buf.len());
        let mut u16s = buf[..len].to_vec();
        while u16s.last() == Some(&0) {
            u16s.pop();
        }
        Ok((String::from_utf16_lossy(&u16s), value_type))
    }
}

#[cfg(target_os = "windows")]
fn write_system_path(
    value: &str,
    value_type: windows::Win32::System::Registry::REG_VALUE_TYPE,
) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::*;

    let key_name = wide_null(ENV_REG_KEY);
    let value_name = wide_null("Path");
    let data = wide_null(value);

    unsafe {
        let mut hkey = HKEY::default();
        let err = RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key_name.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if err != ERROR_SUCCESS {
            return Err(format!(
                "Failed to open system environment registry key for writing: {:?}",
                err
            ));
        }

        let bytes =
            std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * std::mem::size_of::<u16>());
        let err = RegSetValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            0,
            value_type,
            Some(bytes),
        );
        let _ = RegCloseKey(hkey);
        if err != ERROR_SUCCESS {
            return Err(format!("Failed to write system PATH: {:?}", err));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn normalize_path_entry(p: &str) -> String {
    p.trim()
        .trim_matches('"')
        .trim_end_matches('\\')
        .to_string()
}

#[cfg(target_os = "windows")]
fn modify_system_path(dir: &Path, add: bool) -> Result<(), String> {
    use windows::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};

    let entry = normalize_path_entry(&dir.to_string_lossy());
    let (current, mut value_type) = read_system_path()?;

    let mut parts: Vec<String> = current
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    let matches = |p: &str| normalize_path_entry(p).eq_ignore_ascii_case(&entry);
    let present = parts.iter().any(|p| matches(p));

    if add {
        if present {
            println!("   System PATH already contains {}", entry);
            return Ok(());
        }
        parts.push(entry);
    } else {
        if !present {
            println!("   System PATH does not contain {} (skipped)", entry);
            return Ok(());
        }
        parts.retain(|p| !matches(p));
    }

    if value_type != REG_EXPAND_SZ && value_type != REG_SZ {
        value_type = REG_EXPAND_SZ;
    }

    write_system_path(&parts.join(";"), value_type)?;
    println!(
        "   System PATH updated ({}).",
        if add { "added" } else { "removed" }
    );
    Ok(())
}
