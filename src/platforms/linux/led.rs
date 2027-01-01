//! Clevo single-zone RGB keyboard backlight protocol (`0x67`).
//!
//! The kernel module only forwards `(cmd, arg)` to WMI; this file knows how to
//! pack the Clevo LED commands.
//!
//! Colour packing is `0xF0000000 | (B << 16) | (R << 8) | G` — Clevo expects
//! the channels in B, R, G order, not R, G, B.

use std::sync::atomic::{AtomicBool, Ordering};

use super::module;

const CMD_SET_KB_RGB_LEDS: u32 = 0x67;

// On the single-zone keyboard zone 0 controls the whole keyboard.
const ZONE_WHOLE: u32 = 0xF000_0000;

const SUB_RGB_BRIGHTNESS: u32 = 0xF400_0000;

// Master enable/disable for the RGB backlight. After boot the EC ignores
// colour and brightness commands until the enable packet is sent.
const KB_ENABLE: u32 = 0xE007_F001;
const KB_DISABLE: u32 = 0xE000_3001;

/// Keep the enable state per process so effect frames do not send the master
/// enable before every colour update.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Build the `0x67` argument for a single colour update.
///
/// The single-zone RGB keyboard scales red to 0..180 and blue to 0..200,
/// as done by the Clevo/TUXEDO protocol.
pub fn color_arg(r: u8, g: u8, b: u8) -> u32 {
    let r = r as u32 * 180 / 255;
    let b = b as u32 * 200 / 255;
    ZONE_WHOLE | (b << 16) | (r << 8) | (g as u32)
}

fn brightness_arg(level: u8) -> u32 {
    SUB_RGB_BRIGHTNESS | (level as u32)
}

fn exec_led(arg: u32) -> Result<(), String> {
    module::exec(CMD_SET_KB_RGB_LEDS, arg)?;
    Ok(())
}

/// Send the master-enable packet once per process, before the first colour or
/// brightness command.
fn ensure_enabled() -> Result<(), String> {
    if !ENABLED.load(Ordering::Relaxed) {
        exec_led(KB_ENABLE)?;
        ENABLED.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Set the static keyboard colour.
pub fn set_color(r: u8, g: u8, b: u8) -> Result<(), String> {
    ensure_enabled()?;
    exec_led(color_arg(r, g, b))
}

/// Set keyboard backlight brightness (`0` = off, `255` = maximum).
pub fn set_brightness(level: u8) -> Result<(), String> {
    ensure_enabled()?;
    exec_led(brightness_arg(level))
}

/// Enable or disable the keyboard backlight master switch.
pub fn set_power(on: bool) -> Result<(), String> {
    if on {
        exec_led(KB_ENABLE)?;
        ENABLED.store(true, Ordering::Relaxed);
    } else {
        exec_led(KB_DISABLE)?;
        ENABLED.store(false, Ordering::Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_scales_red_and_blue_and_uses_brg_order() {
        assert_eq!(color_arg(255, 255, 255), 0xF0C8_B4FF);
        assert_eq!(color_arg(255, 0, 0), 0xF000_B400);
        assert_eq!(color_arg(0, 255, 0), 0xF000_00FF);
        assert_eq!(color_arg(0, 0, 255), 0xF0C8_0000);
        assert_eq!(color_arg(128, 64, 200), 0xF09C_5A40);
    }

    #[test]
    fn brightness_packs_level_in_low_byte() {
        assert_eq!(brightness_arg(0), 0xF400_0000);
        assert_eq!(brightness_arg(128), 0xF400_0080);
        assert_eq!(brightness_arg(255), 0xF400_00FF);
    }

    #[test]
    fn power_packets_match_clevo_protocol() {
        assert_eq!(KB_ENABLE, 0xE007_F001);
        assert_eq!(KB_DISABLE, 0xE000_3001);
    }
}
