use std::time::{Duration, Instant};

use crate::platforms::server::UdpColorServer;

pub(crate) const E131_ADDR: &str = "127.0.0.1:5568";
pub(crate) const DDP_ADDR: &str = "127.0.0.1:4048";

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
    SetMode(EffectMode),
    Stop,
}

impl Request {
    pub fn parse(line: &str) -> Result<Self, String> {
        if line == "stop" {
            Ok(Request::Stop)
        } else {
            EffectMode::parse(line).map(Request::SetMode)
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

/// Переключает текущий эффект и сбрасывает кэш последнего цвета.
/// Возвращает `true`, если демон должен завершиться.
pub(crate) fn apply_request(
    request: Request,
    active: &mut ActiveEffect,
    last_color: &mut Option<(u8, u8, u8)>,
) -> bool {
    match request {
        Request::Stop => true,
        Request::SetMode(mode) => {
            match ActiveEffect::start(mode) {
                Ok(new_effect) => {
                    *active = new_effect;
                    *last_color = None;
                }
                Err(e) => eprintln!("✗ {}", e),
            }
            false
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
}
