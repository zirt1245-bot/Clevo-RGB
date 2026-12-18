mod platforms;

use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::Parser;
use clap::Subcommand;
use platforms::backend;
use platforms::Color;
use platforms::KeyboardBackend;
use std::io::Write;

use platforms::name_color;

#[cfg(target_os = "linux")]
use platforms::linux::setup::{install, uninstall};

#[cfg(target_os = "windows")]
use platforms::server::{run_ddp_server, run_e131_server};
#[cfg(target_os = "windows")]
use platforms::windows::setup::{install, uninstall};

fn help_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Yellow.on_default() | Effects::BOLD)
        .usage(AnsiColor::Yellow.on_default() | Effects::BOLD)
        .literal(AnsiColor::Green.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::Cyan.on_default())
}

#[derive(Parser, Debug)]
#[command(
    name = "Clevo-RGB",
    version,
    about = "Control keyboard backlight color and effects",
    styles = help_styles(),
    arg_required_else_help = true,
    after_help = "Examples:\n  keyboard_backlight -c red\n  keyboard_backlight --back-breath 255 0 128\n  keyboard_backlight -b 50%\n  keyboard_backlight --list-colors",
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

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

    /// Background rainbow effect
    #[arg(long)]
    back_rainbow: bool,

    /// Set breathing effect color by name, RGB values or HEX value [default: white]
    #[arg(long, num_args = 0..=3, value_name = "COLOR | R G B | HEX", default_missing_value = "white")]
    back_breath: Option<Vec<String>>,

    /// Christmas effect
    #[arg(long)]
    back_christmas: bool,

    /// Stop backgound effect
    #[arg(long, short)]
    stop: bool,

    /// Listen E1.31 packets (127.0.0.1:5568)
    #[arg(long)]
    e131: bool,

    /// Listen DDP packets (127.0.0.1:4048)
    #[arg(long)]
    ddp: bool,

    /// Show all available colors
    #[arg(long)]
    list_colors: bool,

    //--------------------------
    #[arg(long, hide = true)]
    internal_daemon: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Install service, permissions and autostart
    Install,

    /// Remove service and autostart
    Uninstall,

    #[command(hide = true)]
    Restore,
}

#[cfg(target_os = "windows")]
fn resolve_color(color: Color<'_>) -> Result<(u8, u8, u8), String> {
    match color {
        Color::Name(name) => name_color::get_color_by_name(name),
        Color::Rgb(r, g, b) => Ok((r, g, b)),
    }
}

fn main() {
    let cli = Cli::parse();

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

    // Показать варианты цветов
    if cli.list_colors {
        name_color::show_available_colors();
        return;
    }

    // Инициализация
    let kb = match backend::init_backend() {
        Ok(controller) => controller,
        Err(e) => {
            eprintln!("✗ Error: {}", e);
            std::process::exit(1);
        }
    };

    // Команда восстановления состояния
    if let Some(Commands::Restore) = cli.command {
        if let Err(e) = kb.restore_state() {
            eprintln!("✗ Error restoring state: {}", e);
            std::process::exit(1);
        }
        return;
    }

    // Включить или выключить
    if cli.off {
        if check_and_stop_daemon(&kb) {
            if let Err(e) = kb.set_power(false) {
                eprintln!("✗ Error turning off: {}", e);
            }
        }
    } else if cli.on {
        if let Err(e) = kb.set_power(true) {
            eprintln!("✗ Error turning on: {}", e);
        }
    }

    // Включить цвета или свой RGB\HEX
    if let Some(args) = &cli.color {
        if check_and_stop_daemon(&kb) {
            match parse_color_args(args) {
                Ok(color) => {
                    if let Err(e) = kb.set_color(color) {
                        eprintln!("❌ Error setting color: {}", e);
                    }
                }
                Err(e) => eprintln!("❌ Error: {}", e),
            }
        }
    }

    // Яркость
    if let Some(brightness_input) = cli.brightness {
        if let Err(e) = kb.set_brightness(&brightness_input) {
            eprintln!("✗ Error: {}", e);
        }
    }

    // Эффекты/Демоны --------------------------------------

    // Радуга
    if cli.back_rainbow && check_and_stop_daemon(&kb) {
        if let Err(e) = kb.set_background_rainbow(true) {
            eprintln!("✗ Error setting background: {}", e);
        }
    }

    // Дыхание с готовым цветом или RGB\HEX
    if let Some(args) = &cli.back_breath {
        if check_and_stop_daemon(&kb) {
            match parse_color_args(args) {
                Ok(color) => {
                    if let Err(e) = kb.set_background_breath(color) {
                        eprintln!("❌ Error setting background breath: {}", e);
                    }
                }
                Err(e) => eprintln!("❌ Error: {}", e),
            }
        }
    }

    // Рождественский эффект (временно)
    if cli.back_christmas && check_and_stop_daemon(&kb) {
        if let Err(e) = kb.set_background_christmas(true) {
            eprintln!("✗ Error setting background: {}", e)
        }
    }

    // Слушать E1.31 протокол
    if cli.e131 && check_and_stop_daemon(&kb) {
        if let Err(e) = kb.set_background_listen_e131(true) {
            eprintln!("✗ Error setting background E1.31: {}", e)
        }
    }

    // Слушать DPP протокол
    if cli.ddp && check_and_stop_daemon(&kb) {
        if let Err(e) = kb.set_background_listen_ddp(true) {
            eprintln!("✗ Error setting background DDP: {}", e)
        }
    }

    // Остановить любой демон
    if cli.stop {
        if let Err(e) = kb.set_stop() {
            eprintln!("✗ Error stopping background: {}", e);
        }
    }
    // --------------------------------

    // Аргументы для Windows
    #[cfg(target_os = "windows")]
    if cli.internal_daemon {
        if cli.e131 {
            if let Err(e) = run_e131_server("127.0.0.1:5568", |r, g, b| {
                if let Err(e) = kb.set_color(Color::Rgb(r, g, b)) {
                    eprintln!("Error in set_color in cli.e131: {}", e);
                }
            }) {
                eprintln!("Error running E1.31 server: {}", e);
            };
        } else if cli.ddp {
            if let Err(e) = run_ddp_server("127.0.0.1:4048", |r, g, b| {
                if let Err(e) = kb.set_color(Color::Rgb(r, g, b)) {
                    eprintln!("Error in set_color in cli.ddp: {}", e);
                }
            }) {
                eprintln!("Error running DDP server: {}", e);
            };
        } else if cli.back_christmas {
            kb.run_christmas();
        } else if let Some(args) = &cli.back_breath {
            match parse_color_args(args).and_then(resolve_color) {
                Ok((r, g, b)) => kb.run_breath(r, g, b),
                Err(e) => {
                    eprintln!("✗ {}", e);
                    std::process::exit(1);
                }
            }
        } else {
            kb.run_rainbow();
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

fn check_and_stop_daemon(kb: &dyn KeyboardBackend) -> bool {
    if kb.is_daemon_running() {
        print!("Background daemon already running, disable it? [y/N]: ");
        let _ = std::io::stdout().flush();

        let mut input = String::new();
        if std::io::stdin().read_line(&mut input).is_ok() {
            let answer = input.trim().to_lowercase();
            if answer == "y" || answer == "yes" {
                if let Err(e) = kb.set_stop() {
                    eprintln!("✗ Error stopping daemon: {}", e);
                    return false;
                }
                return true;
            }
        }
        return false;
    }

    true
}
