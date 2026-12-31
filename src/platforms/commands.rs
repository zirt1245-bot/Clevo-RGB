use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::platforms::server::UdpColorServer;
use crate::platforms::{Backend, Color};
use crate::PerfProfile;

// можно попробовать добавить .toml файл для констант
pub(crate) const E131_ADDR: &str = "127.0.0.1:5568";
pub(crate) const DDP_ADDR: &str = "127.0.0.1:4048";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commands {
    Off,
    On,
    Color { r: u8, g: u8, b: u8 },
    Brightness(u8),
    Profile(PerfProfile),
}

impl Commands {
    pub fn to_command(self) -> String {
        match self {
            Commands::Off => "off".to_string(),
            Commands::On => "on".to_string(),
            Commands::Color { r, g, b } => format!("color {} {} {}", r, g, b),
            Commands::Brightness(level) => format!("brightness {}", level),
            Commands::Profile(profile) => format!("profile {}", profile_name(profile)),
        }
    }

    pub fn parse(line: &str) -> Result<Self, String> {
        let line = line.trim();
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["off"] => Ok(Commands::Off),
            ["on"] => Ok(Commands::On),
            ["color", r, g, b] => {
                let r = parse_channel(r, "red")?;
                let g = parse_channel(g, "green")?;
                let b = parse_channel(b, "blue")?;
                Ok(Commands::Color { r, g, b })
            }
            ["brightness", value] => value
                .parse::<u8>()
                .map(Commands::Brightness)
                .map_err(|_| format!("Invalid brightness value '{}'", value)),
            ["profile", profile] => parse_profile(profile).map(Commands::Profile),
            _ => Err(format!("Unknown command '{}'", line)),
        }
    }

    /// `Off` и `Color` заменяют активный эффект статическим состоянием,
    /// остальные команды выполняются поверх текущего эффекта.
    pub fn stops_effect(self) -> bool {
        matches!(self, Commands::Off | Commands::Color { .. })
    }
}

fn profile_name(profile: PerfProfile) -> &'static str {
    match profile {
        PerfProfile::Quiet => "quiet",
        PerfProfile::PowerSaving => "power_saving",
        PerfProfile::Performance => "performance",
        PerfProfile::Entertainment => "entertainment",
    }
}

fn parse_profile(value: &str) -> Result<PerfProfile, String> {
    match value {
        "quiet" => Ok(PerfProfile::Quiet),
        "power_saving" => Ok(PerfProfile::PowerSaving),
        "performance" => Ok(PerfProfile::Performance),
        "entertainment" => Ok(PerfProfile::Entertainment),
        _ => Err(format!("Invalid profile '{}'", value)),
    }
}

/// Парсит яркость из CLI-формата (`128`, `50%`) в значение 0..=255.
pub fn parse_brightness(input: &str) -> Result<u8, String> {
    let input = input.trim();
    if let Some(percent) = input.strip_suffix('%') {
        let percent = percent
            .parse::<f32>()
            .map_err(|_| "Invalid brightness percentage".to_string())?;
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err("Brightness percentage must be between 0 and 100".to_string());
        }
        Ok(((percent / 100.0) * 255.0).round() as u8)
    } else {
        let value = input
            .parse::<u16>()
            .map_err(|_| "Invalid brightness value; use 0-255 or 0%-100%".to_string())?;
        if value > 255 {
            return Err("Brightness must be between 0 and 255".to_string());
        }
        Ok(value as u8)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectMode {
    Rainbow,
    Christmas,
    Breath { r: u8, g: u8, b: u8 },
    E131,
    Ddp,
}

impl EffectMode {
    pub fn to_command(self) -> String {
        match self {
            EffectMode::Rainbow => "rainbow".to_string(),
            EffectMode::Christmas => "christmas".to_string(),
            EffectMode::Breath { r, g, b } => format!("breath {} {} {}", r, g, b),
            EffectMode::E131 => "e131".to_string(),
            EffectMode::Ddp => "ddp".to_string(),
        }
    }

    pub fn parse(line: &str) -> Result<Self, String> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        match parts.as_slice() {
            ["rainbow"] => Ok(EffectMode::Rainbow),
            ["christmas"] => Ok(EffectMode::Christmas),
            ["e131"] => Ok(EffectMode::E131),
            ["ddp"] => Ok(EffectMode::Ddp),
            ["breath", r, g, b] => {
                let r = parse_channel(r, "red")?;
                let g = parse_channel(g, "green")?;
                let b = parse_channel(b, "blue")?;
                Ok(EffectMode::Breath { r, g, b })
            }
            _ => Err(format!("Unknown command '{}'", line)),
        }
    }
}

fn parse_channel(value: &str, name: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .map_err(|_| format!("Invalid {} value '{}'", name, value))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Command(Commands),
    SetMode(EffectMode),
    Stop,
    Standby,
}

impl Request {
    pub fn to_command(self) -> String {
        match self {
            Request::Command(command) => command.to_command(),
            Request::SetMode(mode) => mode.to_command(),
            Request::Stop => "stop".to_string(),
            Request::Standby => "standby".to_string(),
        }
    }

    pub fn parse(line: &str) -> Result<Self, String> {
        let line = line.trim();
        if line == "stop" {
            return Ok(Request::Stop);
        }
        if line == "standby" {
            return Ok(Request::Standby);
        }

        match line.split_whitespace().next().unwrap_or("") {
            "off" | "on" | "color" | "brightness" | "profile" => {
                Commands::parse(line).map(Request::Command)
            }
            _ => EffectMode::parse(line).map(Request::SetMode),
        }
    }
}

pub(crate) enum ActiveEffect {
    Rainbow {
        start: Instant,
    },
    Christmas {
        start: Instant,
    },
    Breath {
        start: Instant,
        base_r: u8,
        base_g: u8,
        base_b: u8,
    },
    E131(UdpColorServer),
    Ddp(UdpColorServer),
}

impl ActiveEffect {
    pub fn start(mode: EffectMode) -> Result<Self, String> {
        Ok(match mode {
            EffectMode::Rainbow => Self::Rainbow {
                start: Instant::now(),
            },
            EffectMode::Christmas => Self::Christmas {
                start: Instant::now(),
            },
            EffectMode::Breath { r, g, b } => Self::Breath {
                start: Instant::now(),
                base_r: r,
                base_g: g,
                base_b: b,
            },
            EffectMode::E131 => Self::E131(
                UdpColorServer::e131(E131_ADDR)
                    .map_err(|e| format!("Failed to bind E1.31 server on {}: {}", E131_ADDR, e))?,
            ),
            EffectMode::Ddp => Self::Ddp(
                UdpColorServer::ddp(DDP_ADDR)
                    .map_err(|e| format!("Failed to bind DDP server on {}: {}", DDP_ADDR, e))?,
            ),
        })
    }

    pub fn frame_interval(&self) -> Duration {
        match self {
            Self::Breath { .. } => Duration::from_millis(10),
            Self::E131(_) | Self::Ddp(_) => Duration::from_millis(1),
            Self::Rainbow { .. } | Self::Christmas { .. } => Duration::from_millis(16),
        }
    }

    pub fn tick(&mut self, now: Instant) -> Result<Option<(u8, u8, u8)>, String> {
        match self {
            Self::Rainbow { start } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                // Старая скорость: +0.002 hue за кадр ~16 мс => 0.125 оборота в секунду.
                let hue = (elapsed * 0.125).fract();
                Ok(Some(hsv_to_rgb(hue, 1.0, 1.0)))
            }
            Self::Christmas { start } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                // Значение phase плавно меняется от 0.0 до 1.0
                let phase = (elapsed * 2.5).sin() + 1.0;
                let phase = phase / 2.0;
                let gb = (255.0 * phase).round() as u8;
                Ok(Some((255, gb, gb)))
            }
            Self::Breath {
                start,
                base_r,
                base_g,
                base_b,
            } => {
                let elapsed = now.saturating_duration_since(*start).as_secs_f32();
                let phase = ((elapsed * 2.0).sin() + 1.0) / 2.0;
                let r = (*base_r as f32 * phase).round() as u8;
                let g = (*base_g as f32 * phase).round() as u8;
                let b = (*base_b as f32 * phase).round() as u8;
                Ok(Some((r, g, b)))
            }
            Self::E131(server) => {
                let mut color = None;
                server
                    .poll(|r, g, b| color = Some((r, g, b)))
                    .map_err(|e| format!("E1.31 server error: {}", e))?;
                Ok(color)
            }
            Self::Ddp(server) => {
                let mut color = None;
                server
                    .poll(|r, g, b| color = Some((r, g, b)))
                    .map_err(|e| format!("DDP server error: {}", e))?;
                Ok(color)
            }
        }
    }
}

/// Выполняет root-команду через backend. Используется и демоном, и при
/// локальном применении (если команда пришла в уже запущенный процесс).
pub fn execute_command(command: Commands, kb: &dyn Backend) -> Result<(), String> {
    match command {
        Commands::Off => kb.set_power(false),
        Commands::On => kb.set_power(true),
        Commands::Color { r, g, b } => kb.set_color(Color::Rgb(r, g, b)),
        Commands::Brightness(level) => kb.set_brightness(&level.to_string()),
        Commands::Profile(profile) => kb.set_profile_ec(profile),
    }
}

/// Запрос, пришедший от клиента. Для обычных команд клиент ждёт результат
/// применения; для `Stop` ответ отправляется сразу в обработчике соединения.
pub struct PendingRequest {
    pub request: Request,
    pub reply: Option<Sender<Result<(), String>>>,
}

/// Применяет запрос и отправляет результат ожидающему клиенту.
/// Возвращает `true`, если демон должен завершиться.
pub(crate) fn process_pending_request(
    pending: PendingRequest,
    active: &mut Option<ActiveEffect>,
    last_color: &mut Option<(u8, u8, u8)>,
    kb: &dyn Backend,
) -> bool {
    let result = apply_request(pending.request, active, last_color, kb);
    let should_stop = matches!(result, Ok(true));

    if let Err(e) = &result {
        eprintln!("✗ {}", e);
    }
    if let Some(reply) = pending.reply {
        let reply_result = match result {
            Ok(_) => Ok(()),
            Err(e) => Err(e),
        };
        let _ = reply.send(reply_result);
    }

    should_stop
}

/// Применяет запрос к демону.
/// Возвращает `true`, если демон должен завершиться.
pub(crate) fn apply_request(
    request: Request,
    active: &mut Option<ActiveEffect>,
    last_color: &mut Option<(u8, u8, u8)>,
    kb: &dyn Backend,
) -> Result<bool, String> {
    match request {
        Request::Stop => Ok(true),
        Request::Standby => {
            *active = None;
            *last_color = None;
            Ok(false)
        }
        Request::SetMode(mode) => {
            let effect = ActiveEffect::start(mode)?;
            *active = Some(effect);
            *last_color = None;
            Ok(false)
        }
        Request::Command(command) => {
            if command.stops_effect() {
                *active = None;
                *last_color = None;
            }
            execute_command(command, kb)?;
            Ok(false)
        }
    }
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let i = (h * 6.0).floor() as i32;
    let f = h * 6.0 - i as f32;

    let p = (v * (1.0 - s) * 255.0) as u8;
    let q = (v * (1.0 - s * f) * 255.0) as u8;
    let t = (v * (1.0 - s * (1.0 - f)) * 255.0) as u8;
    let v_u8 = (v * 255.0) as u8;

    match i % 6 {
        0 => (v_u8, t, p),
        1 => (q, v_u8, p),
        2 => (p, v_u8, t),
        3 => (p, q, v_u8),
        4 => (t, p, v_u8),
        _ => (v_u8, p, q),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn effect_mode_command_roundtrip() {
        let modes = [
            EffectMode::Rainbow,
            EffectMode::Christmas,
            EffectMode::Breath { r: 1, g: 2, b: 3 },
            EffectMode::E131,
            EffectMode::Ddp,
        ];

        for mode in modes {
            assert_eq!(EffectMode::parse(&mode.to_command()), Ok(mode));
        }
    }

    #[test]
    fn rejects_unknown_and_invalid_commands() {
        assert!(Request::parse("").is_err());
        assert!(Request::parse("unknown").is_err());
        assert!(Request::parse("breath 1 2").is_err());
        assert!(Request::parse("breath 1 2 999").is_err());
        assert!(Request::parse("breath r g b").is_err());
        assert_eq!(Request::parse("stop"), Ok(Request::Stop));
    }

    #[test]
    fn effect_frames_match_original_formulas() {
        let start = Instant::now();

        let mut rainbow = ActiveEffect::Rainbow { start };
        assert_eq!(
            rainbow.tick(start).unwrap(),
            Some(hsv_to_rgb(0.0, 1.0, 1.0))
        );
        assert_eq!(
            rainbow.tick(start + Duration::from_secs(2)).unwrap(),
            Some(hsv_to_rgb(0.25, 1.0, 1.0))
        );

        let mut christmas = ActiveEffect::Christmas { start };
        assert_eq!(christmas.tick(start).unwrap(), Some((255, 128, 128)));

        let mut breath = ActiveEffect::Breath {
            start,
            base_r: 100,
            base_g: 200,
            base_b: 50,
        };
        assert_eq!(breath.tick(start).unwrap(), Some((50, 100, 25)));
    }

    #[test]
    fn commands_roundtrip() {
        let commands = [
            Commands::Off,
            Commands::On,
            Commands::Color { r: 1, g: 2, b: 3 },
            Commands::Brightness(128),
            Commands::Profile(PerfProfile::Quiet),
            Commands::Profile(PerfProfile::PowerSaving),
            Commands::Profile(PerfProfile::Performance),
            Commands::Profile(PerfProfile::Entertainment),
        ];

        for command in commands {
            assert_eq!(Commands::parse(&command.to_command()), Ok(command));
        }
    }

    #[test]
    fn rejects_invalid_commands() {
        for line in [
            "color 1 2",
            "color 1 2 999",
            "color r g b",
            "brightness 256",
            "brightness abc",
            "profile turbo",
            "off extra",
        ] {
            assert!(
                Commands::parse(line).is_err(),
                "expected '{line}' to be rejected"
            );
        }
    }

    #[test]
    fn request_parses_commands_and_effects() {
        assert_eq!(
            Request::parse("color 1 2 3"),
            Ok(Request::Command(Commands::Color { r: 1, g: 2, b: 3 }))
        );
        assert_eq!(
            Request::parse("rainbow"),
            Ok(Request::SetMode(EffectMode::Rainbow))
        );
        assert_eq!(Request::parse("stop"), Ok(Request::Stop));
    }

    #[test]
    fn parses_brightness_input() {
        assert_eq!(parse_brightness("0"), Ok(0));
        assert_eq!(parse_brightness("128"), Ok(128));
        assert_eq!(parse_brightness("255"), Ok(255));
        assert_eq!(parse_brightness("50%"), Ok(128));
        for bad in ["256", "-1", "101%", "-5%", "abc"] {
            assert!(parse_brightness(bad).is_err());
        }
    }

    struct MockBackend {
        calls: RefCell<Vec<String>>,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
            }
        }

        fn record(&self, call: String) {
            self.calls.borrow_mut().push(call);
        }

        fn take_calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl Backend for MockBackend {
        fn set_color(&self, color: Color) -> Result<(), String> {
            let call = match color {
                Color::Name(name) => format!("color name {}", name),
                Color::Rgb(r, g, b) => format!("color {} {} {}", r, g, b),
            };
            self.record(call);
            Ok(())
        }

        fn run_command(&self, command: Commands) -> Result<(), String> {
            execute_command(command, self)
        }

        fn run_request(&self, _command: Request) -> Result<(), String> {
            Ok(())
        }

        fn set_power(&self, on: bool) -> Result<(), String> {
            self.record(format!("power {}", on));
            Ok(())
        }

        fn set_brightness(&self, level: &str) -> Result<(), String> {
            self.record(format!("brightness {}", level));
            Ok(())
        }

        fn set_background_rainbow(&self, _on: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_background_breath(&self, _color: Color) -> Result<(), String> {
            Ok(())
        }

        fn set_background_christmas(&self, _on: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_background_listen_e131(&self, _on: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_background_listen_ddp(&self, _on: bool) -> Result<(), String> {
            Ok(())
        }

        fn set_background_idle(&self, _on: bool, _timeout: Duration) -> Result<(), String> {
            Ok(())
        }

        fn is_idle_daemon_running(&self) -> bool {
            false
        }

        fn stop_idle_daemon(&self) -> Result<(), String> {
            Ok(())
        }

        fn set_stop(&self) -> Result<(), String> {
            Ok(())
        }

        fn restore_state(&self) -> Result<(), String> {
            Ok(())
        }

        fn set_profile_ec(&self, profile: PerfProfile) -> Result<(), String> {
            self.record(format!("profile {:?}", profile));
            Ok(())
        }
    }

    #[test]
    fn off_and_color_stop_active_effect() {
        for (command, expected_call) in [
            (Commands::Off, "power false"),
            (Commands::Color { r: 1, g: 2, b: 3 }, "color 1 2 3"),
        ] {
            let kb = MockBackend::new();
            let mut active = Some(ActiveEffect::Rainbow {
                start: Instant::now(),
            });
            let mut last_color = Some((255, 255, 255));

            assert_eq!(
                apply_request(Request::Command(command), &mut active, &mut last_color, &kb),
                Ok(false)
            );
            assert!(active.is_none());
            assert_eq!(last_color, None);
            assert_eq!(kb.take_calls(), vec![expected_call.to_string()]);
        }
    }

    #[test]
    fn other_commands_keep_active_effect() {
        for (command, expected_call) in [
            (Commands::On, "power true"),
            (Commands::Brightness(128), "brightness 128"),
            (
                Commands::Profile(PerfProfile::Performance),
                "profile Performance",
            ),
        ] {
            let kb = MockBackend::new();
            let mut active = Some(ActiveEffect::Rainbow {
                start: Instant::now(),
            });
            let mut last_color = Some((255, 255, 255));

            assert_eq!(
                apply_request(Request::Command(command), &mut active, &mut last_color, &kb),
                Ok(false)
            );
            assert!(active.is_some());
            assert_eq!(last_color, Some((255, 255, 255)));
            assert_eq!(kb.take_calls(), vec![expected_call.to_string()]);
        }
    }

    #[test]
    fn test_hsv_red() {
        // h=0, s=1, v=1 → pure red
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), (255, 0, 0));
    }

    #[test]
    fn test_hsv_green() {
        // h=1/3, s=1, v=1 → pure green
        assert_eq!(hsv_to_rgb(1.0 / 3.0, 1.0, 1.0), (0, 255, 0));
    }

    #[test]
    fn test_hsv_blue() {
        // h=2/3, s=1, v=1 → pure blue
        assert_eq!(hsv_to_rgb(2.0 / 3.0, 1.0, 1.0), (0, 0, 255));
    }

    #[test]
    fn test_hsv_white_when_saturation_zero() {
        // s=0 → grayscale, v=1 → white
        assert_eq!(hsv_to_rgb(0.5, 0.0, 1.0), (255, 255, 255));
        assert_eq!(hsv_to_rgb(0.0, 0.0, 1.0), (255, 255, 255));
    }

    #[test]
    fn test_hsv_black_when_value_zero() {
        // v=0 → black regardless of hue/saturation
        assert_eq!(hsv_to_rgb(0.0, 1.0, 0.0), (0, 0, 0));
        assert_eq!(hsv_to_rgb(0.5, 1.0, 0.0), (0, 0, 0));
    }

    #[test]
    fn test_hsv_wraps_at_one() {
        // h=1.0 should wrap to same as h=0.0
        assert_eq!(hsv_to_rgb(1.0, 1.0, 1.0), hsv_to_rgb(0.0, 1.0, 1.0));
    }

    #[test]
    fn test_hsv_half_brightness() {
        // v=0.5 → colors at half intensity
        assert_eq!(hsv_to_rgb(0.0, 1.0, 0.5), (127, 0, 0));
    }

    #[test]
    fn standby_clears_active_effect_but_keeps_daemon() {
        let kb = MockBackend::new();
        let mut active = Some(ActiveEffect::Rainbow {
            start: Instant::now(),
        });
        let mut last_color = Some((255, 255, 255));

        assert_eq!(
            apply_request(Request::Standby, &mut active, &mut last_color, &kb),
            Ok(false)
        );
        assert!(active.is_none());
        assert_eq!(last_color, None);
        assert!(kb.take_calls().is_empty());
    }
}
