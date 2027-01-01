mod platforms;

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::Subcommand;
use clap::{Parser, ValueEnum};
use colored::Colorize;
use platforms::backend;
use platforms::commands::{parse_brightness, Commands as BackendCommand, Request};
use platforms::Backend;
use platforms::Color;
use std::io::Write;
use std::time::Duration;

use platforms::name_color;

#[cfg(target_os = "linux")]
use platforms::linux::setup::{install, uninstall};

#[cfg(target_os = "windows")]
use platforms::windows::setup::{install, uninstall};

fn help_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Yellow.on_default() | Effects::BOLD)
        .usage(AnsiColor::Yellow.on_default() | Effects::BOLD)
        .literal(AnsiColor::Green.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::Cyan.on_default())
}

// Профили производительности
#[derive(Debug, Clone, Copy, ValueEnum, Eq, PartialEq)]
#[repr(i32)]
pub enum PerfProfile {
    Quiet = 0,
    #[value(name = "power_saving")]
    PowerSaving = 1,
    Performance = 2,
    Entertainment = 3,
}

#[derive(Parser, Debug)]
#[command(
    name = "Clevo-ctl",
    version,
    about = "Control keyboard backlight color, effects and performance profiles",
    styles = help_styles(),
    arg_required_else_help = true,
    after_help = { after_help_text() },
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
    /// Stop any daemon
    #[arg(long)]
    stop: bool,
    /// Standby mode
    #[arg(long, short)]
    standby: bool,
    /// Change profile mode (might not work) [default: entertainment]
    #[arg(long, num_args = 0..=1, value_enum, require_equals = false, default_missing_value = "entertainment", value_name = "PROFILE")]
    profile: Option<PerfProfile>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Install binary, state file, and autostart service
    Install,

    /// Remove binary, state file, and autostart service
    Uninstall,

    /// RGB keyboard backlight
    Led {
        /// Turn backlight off
        #[arg(long)]
        off: bool,
        /// Turn backlight on
        #[arg(long)]
        on: bool,
        /// Set static color by name (e.g., red, random), RGB values (e.g., 255 0 0) or HEX value (e.g., FF0000 or "#FF0000") [default: white]
        #[arg(short, long, num_args = 0..=3, value_name = "COLOR | R G B | HEX", default_missing_value = "white")]
        color: Option<Vec<String>>,
        /// Brightness (0-255 or 0%-100%; 0 turns backlight off)
        #[arg(short, long)]
        brightness: Option<String>,
        /// Rainbow effect
        #[arg(long)]
        rainbow: bool,
        /// Set breathing effect color by name, RGB values or HEX value [default: white]
        #[arg(long, num_args = 0..=3, value_name = "COLOR | R G B | HEX", default_missing_value = "white")]
        breath: Option<Vec<String>>,
        /// Christmas effect
        #[arg(long)]
        christmas: bool,
        /// Fade backlight out when idle; optional timeout in seconds [default: 5] (wake on any key press, works on top of any color or effect)
        #[arg(
            long,
            num_args = 0..=1,
            default_missing_value = "5",
            value_name = "SECONDS",
            value_parser = parse_idle_timeout
        )]
        idle: Option<Duration>,
        /// Listen E1.31 packets (127.0.0.1:5568)
        #[arg(long)]
        e131: bool,
        /// Listen DDP packets (127.0.0.1:4048)
        #[arg(long)]
        ddp: bool,
        /// Show all available colors
        #[arg(long, short)]
        list_colors: bool,
    },

    #[command(hide = true)]
    Restore,

    #[command(hide = true)]
    Daemon,
}

fn parse_idle_timeout(value: &str) -> Result<Duration, String> {
    let seconds = value
        .parse::<f32>()
        .map_err(|_| format!("Invalid idle timeout '{}': expected seconds, e.g. 5", value))?;
    if !seconds.is_finite() || seconds <= 0.0 {
        return Err("Idle timeout must be a positive number of seconds".to_string());
    }
    if seconds > 86_400.0 {
        return Err("Idle timeout must not exceed 86400 seconds".to_string());
    }
    Ok(Duration::from_secs_f32(seconds))
}

#[cfg(target_os = "linux")]
fn get_system_model() -> Option<String> {
    let vendor = std::fs::read_to_string("/sys/class/dmi/id/sys_vendor").ok()?;
    let product = std::fs::read_to_string("/sys/class/dmi/id/product_name").ok()?;
    Some(format!("{} {}", vendor.trim(), product.trim()))
}

#[cfg(target_os = "windows")]
fn get_system_model() -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    fn read(name: &str) -> Option<String> {
        let subkey: Vec<u16> = r"HARDWARE\DESCRIPTION\System\BIOS"
            .encode_utf16()
            .chain([0])
            .collect();
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut buf = [0u16; 128];
        let mut size = (buf.len() * 2) as u32;
        let err = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                PCWSTR(name.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        (err == ERROR_SUCCESS).then(|| {
            let len = (size as usize / 2).saturating_sub(1).min(buf.len());
            String::from_utf16_lossy(&buf[..len]).to_string()
        })
    }

    Some(format!(
        "{} {}",
        read("SystemManufacturer")?,
        read("SystemProductName")?
    ))
}

fn is_tested_model(model: &str) -> bool {
    matches!(model.to_lowercase().as_str(), "gigabyte g6x9kg")
}

fn is_tested_hardware() -> bool {
    is_tested_model(&get_system_model().unwrap_or_default())
}

fn after_help_for(tested: bool) -> String {
    let examples = "\
Examples:
  Led:
    Clevo-ctl led -c red
    Clevo-ctl led --breath 255 0 128
    Clevo-ctl led --idle 5
    Clevo-ctl led -b 50%
    Clevo-ctl led --list-colors
  Ctl:
    Clevo-ctl --profile performance";

    match tested {
        true => examples.to_string(),
        false => format!("{examples}\n\nWarning: tested on GIGABYTE G6X9KG only"),
    }
}

fn after_help_text() -> String {
    after_help_for(is_tested_hardware())
}

fn main() {
    #[cfg(target_os = "windows")]
    if let Some(code) = platforms::windows::run_daemon_from_env() {
        std::process::exit(code);
    }

    let cli = Cli::parse();

    // Main-демон запускается systemd как foreground-сервис и получает сокет
    // через socket activation. До init_backend() не доходит.
    #[cfg(target_os = "linux")]
    if matches!(&cli.command, Some(Commands::Daemon)) {
        platforms::linux::run_main_daemon();
    }

    match cli.command {
        // Установка
        Some(Commands::Install) => {
            if let Err(e) = install() {
                eprintln!("✗ Install error: {}", e);
                std::process::exit(1);
            }
            return;
        }

        // Удалить
        Some(Commands::Uninstall) => {
            if let Err(e) = uninstall() {
                eprintln!("✗ Uninstall error: {}", e);
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }

    // Инициализация
    let kb = match backend::init_backend() {
        Ok(controller) => controller,
        Err(e) => {
            eprintln!("✗ Error: {}", e);
            std::process::exit(1);
        }
    };

    match cli.command {
        // Команда восстановления состояния
        Some(Commands::Restore) => {
            if let Err(e) = kb.restore_state() {
                eprintln!("✗ Error restoring state: {}", e);
                std::process::exit(1);
            }
            return;
        }

        Some(Commands::Led {
            off,
            on,
            color,
            brightness,
            rainbow,
            breath,
            christmas,
            idle,
            e131,
            ddp,
            list_colors,
        }) => {
            // Показать варианты цветов
            if list_colors {
                name_color::show_available_colors();
                return;
            }

            // Включить или выключить
            if off {
                if check_and_stop_idle_daemon(&kb) {
                    if let Err(e) = kb.run_command(BackendCommand::Off) {
                        eprintln!("✗ Error turning off: {}", e);
                    } else {
                        println!("Turned off");
                    }
                }
            } else if on && check_and_stop_idle_daemon(&kb) {
                if let Err(e) = kb.run_command(BackendCommand::On) {
                    eprintln!("✗ Error turning on: {}", e);
                } else {
                    println!("Turned on");
                }
            }

            // Включить цвета или свой RGB\HEX
            if let Some(args) = &color {
                match resolve_color(args) {
                    Ok((r, g, b)) => {
                        if let Err(e) = kb.run_command(BackendCommand::Color { r, g, b }) {
                            eprintln!("❌ Error setting color: {}", e);
                        } else {
                            println!("Color set to: {}", args.join(" ").truecolor(r, g, b));
                        }
                    }
                    Err(e) => eprintln!("❌ Error: {}", e),
                }
            }

            // Яркость
            if let Some(brightness_input) = brightness {
                if check_and_stop_idle_daemon(&kb) {
                    match parse_brightness(&brightness_input) {
                        Ok(level) => {
                            if let Err(e) = kb.run_command(BackendCommand::Brightness(level)) {
                                eprintln!("✗ Error: {}", e);
                            } else {
                                println!("Brightness set to: {}", brightness_input);
                            }
                        }
                        Err(e) => eprintln!("✗ Error: {}", e),
                    }
                }
            }

            // Эффекты --------------------------------------

            // Радуга
            if rainbow {
                if let Err(e) = kb.set_background_rainbow(true) {
                    eprintln!("✗ Error setting background: {}", e);
                } else {
                    println!("Rainbow effect started");
                }
            }

            // Дыхание с готовым цветом или RGB\HEX
            if let Some(args) = &breath {
                match parse_color_args(args) {
                    Ok(color) => {
                        if let Err(e) = kb.set_background_breath(color) {
                            eprintln!("✗ Error setting background breath: {}", e);
                        } else {
                            println!("Breath effect started ({})", args.join(" "));
                        }
                    }
                    Err(e) => eprintln!("❌ Error: {}", e),
                }
            }

            // Рождественский эффект (временно)
            if christmas {
                if let Err(e) = kb.set_background_christmas(true) {
                    eprintln!("✗ Error setting background: {}", e)
                } else {
                    println!("Christmas effect started");
                }
            }

            // Слушать E1.31 протокол
            if e131 {
                if let Err(e) = kb.set_background_listen_e131(true) {
                    eprintln!("✗ Error setting background E1.31: {}", e)
                } else {
                    println!("Listening for E1.31 protocol");
                }
            }

            // Слушать DPP протокол
            if ddp {
                if let Err(e) = kb.set_background_listen_ddp(true) {
                    eprintln!("✗ Error setting background DDP: {}", e)
                } else {
                    println!("Listening for DDP protocol");
                }
            }

            // Idle-демон
            if let Some(timeout) = idle {
                if let Err(e) = kb.set_background_idle(true, timeout) {
                    eprintln!("✗ Error starting idle daemon: {}", e);
                } else {
                    println!("Idle daemon started (timeout: {:?})", timeout);
                }
            }
            // --------------------------------
        }

        _ => {}
    }

    // Остановить любой демон
    if cli.stop {
        if let Err(e) = kb.set_stop() {
            eprintln!("✗ Error stopping background: {}", e);
        }
    }

    // поставить в ожидание
    if cli.standby {
        if let Err(e) = kb.run_request(Request::Standby) {
            eprintln!("✗ Error setting standby: {}", e)
        }
    }

    if let Some(value) = cli.profile {
        if let Err(e) = kb.run_command(BackendCommand::Profile(value)) {
            eprintln!("✗ Error setting profile: {}", e);
        } else {
            println!("✓ Sent performance profile command to EC");
        }
    }
}

fn parse_color_args(args: &[String]) -> Result<Color<'_>, String> {
    match args.len() {
        1 => {
            let input = &args[0];

            if input.starts_with("#") || is_hex_string(input) {
                parse_hex_args(input)
            } else {
                Ok(Color::Name(input))
            }
        }
        3 => {
            let r = args[0]
                .parse::<u8>()
                .map_err(|_| format!("Invalid RED value: {}", args[0]))?;
            let g = args[1]
                .parse::<u8>()
                .map_err(|_| format!("Invalid GREEN value: {}", args[1]))?;
            let b = args[2]
                .parse::<u8>()
                .map_err(|_| format!("Invalid BLUE value: {}", args[2]))?;
            Ok(Color::Rgb(r, g, b))
        }
        _ => Err("Expected color name, HEX code, or 3 RGB values".to_string()),
    }
}

fn parse_hex_args(args: &str) -> Result<Color<'_>, String> {
    let args = args.trim_start_matches('#');

    if args.len() != 6 || !args.is_ascii() {
        return Err("The HEX code must consist of 6 ASCII characters".to_string());
    }

    let r = u8::from_str_radix(&args[0..2], 16).map_err(|_| "Invalid RED value")?;
    let g = u8::from_str_radix(&args[2..4], 16).map_err(|_| "Invalid GREEN value")?;
    let b = u8::from_str_radix(&args[4..6], 16).map_err(|_| "Invalid BLUE value")?;

    Ok(Color::Rgb(r, g, b))
}

fn is_hex_string(s: &str) -> bool {
    let clean = s.strip_prefix('#').unwrap_or(s);
    clean.len() == 6 && clean.chars().all(|c| c.is_ascii_hexdigit())
}

fn resolve_color(args: &[String]) -> Result<(u8, u8, u8), String> {
    match parse_color_args(args)? {
        Color::Rgb(r, g, b) => Ok((r, g, b)),
        Color::Name(name) => name_color::get_color_by_name(name),
    }
}

fn check_and_stop_idle_daemon(kb: &dyn Backend) -> bool {
    if kb.is_idle_daemon_running() {
        print!("Idle daemon already running, disable it? [y/N]: ");
        let _ = std::io::stdout().flush();

        let mut input = String::new();
        if std::io::stdin().read_line(&mut input).is_ok() {
            let answer = input.trim().to_lowercase();
            if answer == "y" || answer == "yes" {
                if let Err(e) = kb.stop_idle_daemon() {
                    eprintln!("✗ Error stopping idle daemon: {}", e);
                    return false;
                }
                return true;
            }
        }
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn led_args(cli: Cli) -> (Option<Duration>, Option<Vec<String>>) {
        match cli.command {
            Some(Commands::Led { idle, breath, .. }) => (idle, breath),
            other => panic!("expected `led` subcommand, got {other:?}"),
        }
    }

    #[test]
    fn idle_without_value_uses_default_timeout() {
        let cli = Cli::try_parse_from(["Clevo-ctl", "led", "--idle"]).unwrap();
        let (idle, _) = led_args(cli);
        assert_eq!(idle, Some(Duration::from_secs(5)));
    }

    #[test]
    fn idle_with_explicit_timeout() {
        let cli = Cli::try_parse_from(["Clevo-ctl", "led", "--idle", "3"]).unwrap();
        assert_eq!(led_args(cli).0, Some(Duration::from_secs(3)));

        let cli = Cli::try_parse_from(["Clevo-ctl", "led", "--idle=2.5"]).unwrap();
        assert_eq!(led_args(cli).0, Some(Duration::from_millis(2500)));
    }

    #[test]
    fn idle_before_another_flag_keeps_default() {
        let cli = Cli::try_parse_from(["Clevo-ctl", "led", "--idle", "--breath", "red"]).unwrap();
        let (idle, breath) = led_args(cli);
        assert_eq!(idle, Some(Duration::from_secs(5)));
        assert_eq!(breath, Some(vec!["red".to_string()]));
    }

    #[test]
    fn idle_with_timeout_and_another_flag() {
        let cli =
            Cli::try_parse_from(["Clevo-ctl", "led", "--idle", "3", "--breath", "red"]).unwrap();
        let (idle, breath) = led_args(cli);
        assert_eq!(idle, Some(Duration::from_secs(3)));
        assert_eq!(breath, Some(vec!["red".to_string()]));
    }

    #[test]
    fn idle_absent_by_default() {
        let cli = Cli::try_parse_from(["Clevo-ctl", "led", "-c", "red"]).unwrap();
        let (idle, _) = led_args(cli);
        assert_eq!(idle, None);
    }

    #[test]
    fn idle_rejects_invalid_timeout() {
        for bad in ["0", "-1", "abc", "NaN", "inf", "999999"] {
            assert!(
                Cli::try_parse_from(["Clevo-ctl", "led", "--idle", bad]).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn tested_model_matching() {
        assert!(is_tested_model("GIGABYTE G6X9KG"));
        assert!(is_tested_model("gigabyte g6x9kg"));
        assert!(!is_tested_model("GIGABYTE G6X9KE"));
        assert!(!is_tested_model("ASUS ROG Strix G16"));
        assert!(!is_tested_model(""));
    }

    #[test]
    fn after_help_hides_warning_on_tested_model() {
        let help = after_help_for(true);
        assert!(help.starts_with("Examples:"));
        assert!(help.contains("Clevo-ctl led --list-colors"));
        assert!(!help.contains("Warning"));
    }

    #[test]
    fn after_help_warns_on_other_hardware() {
        let help = after_help_for(false);
        assert!(help.starts_with("Examples:"));
        assert!(help.ends_with("\n\nWarning: tested on GIGABYTE G6X9KG only"));
    }

    #[test]
    fn standby_test() {
        assert_eq!(Request::parse("standby"), Ok(Request::Standby));
        assert_eq!(
            Request::parse(&Request::Standby.to_command()),
            Ok(Request::Standby)
        );
    }

    #[test]
    fn cli_help_uses_dynamic_after_help() {
        use clap::CommandFactory;

        let help = Cli::command().render_long_help().to_string();
        assert!(help.contains("Examples:"));
        assert_eq!(
            help.contains("Warning: tested on GIGABYTE G6X9KG only"),
            !is_tested_hardware()
        );
    }
}

/* git add *files or .* && git commit -m "*text*" && git push && git tag v*version* && git push origin v*version*
 *
 * Text options: feat:, refactor:, fix:, docs:, ci:, chore:
 *
 * Version change: cargo.toml, git tags, clevo-ctl-main, dkms.conf, readme.md
 */
