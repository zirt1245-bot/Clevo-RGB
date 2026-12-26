/// High-level device controller.
///
/// All WMI command codes are reverse-engineered from LEDLib.dll
/// (LED Manager for Clevo by rzrwolf).
use crate::platforms::windows::wmi::WmiConnection;
use crate::PerfProfile;
use windows::core::Result;

const COLOR_CMD: u32 = 0xF000_0000;

// ── Brightness ───────────────────────────────────────────────────────────────
// 0 turns the backlight off, 255 is maximum.
const BRIGHTNESS_CMD: u32 = 0xF400_0000;

// ── KB power ─────────────────────────────────────────────────────────────────
const KB_DISABLE: u32 = 3_758_096_391; // wmiDisableKBcode
const KB_ENABLE: u32 = 3_758_616_577; // wmiEnableKBcode

pub struct KeyboardController {
    wmi: WmiConnection,
}

impl KeyboardController {
    pub fn new() -> Result<Self> {
        Ok(Self {
            wmi: WmiConnection::new()?,
        })
    }

    pub fn set_color(&self, r: u8, g: u8, b: u8) -> Result<()> {
        self.wmi.invoke_kb(color_packet(r, g, b))
    }

    /// Set global backlight brightness (0 = off, 255 = maximum).
    pub fn set_brightness(&self, value: u8) -> Result<()> {
        self.wmi.invoke_kb(BRIGHTNESS_CMD | value as u32)
    }

    /// Turn keyboard LED on or off.
    pub fn set_power(&self, on: bool) -> Result<()> {
        let code = if on { KB_ENABLE } else { KB_DISABLE };
        self.wmi.invoke_kb(code)
    }

    /// Set firmware performance profile (Quiet/PowerSaving/Performance/Entertainment).
    pub fn set_profile(&self, profile: PerfProfile) -> Result<()> {
        self.wmi.invoke_perf_profile(profile as u32)
    }
}

/// Build the SetKBLED colour packet for a 1-zone RGB keyboard.
///
/// The TUXEDO clevo driver (`clevo_leds.h`) scales red to 0..180 and blue to
/// 0..200 for 1-zone RGB and sends the components in B,R,G order.
fn color_packet(r: u8, g: u8, b: u8) -> u32 {
    let r = r as u32 * 180 / 255;
    let b = b as u32 * 200 / 255;
    COLOR_CMD | (b << 16) | (r << 8) | g as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_packet_scales_r_and_b_and_uses_brg_order() {
        assert_eq!(color_packet(255, 255, 255), 0xF0C8_B4FF);
        assert_eq!(color_packet(255, 0, 0), 0xF000_B400);
        assert_eq!(color_packet(0, 255, 0), 0xF000_00FF);
        assert_eq!(color_packet(0, 0, 255), 0xF0C8_0000);
        assert_eq!(color_packet(128, 64, 200), 0xF09C_5A40);
    }
}
