pub mod commands;
pub mod name_color;
pub mod server;

use std::time::Duration;

use self::commands::{Commands, Request};
use crate::PerfProfile;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub use windows as backend;

#[cfg(target_os = "linux")]
pub use linux as backend;

pub enum Color<'a> {
    Name(&'a str),
    Rgb(u8, u8, u8),
}

pub trait Backend {
    fn set_color(&self, color: Color) -> Result<(), String>;
    fn run_command(&self, command: Commands) -> Result<(), String>;
    fn run_request(&self, command: Request) -> Result<(), String>;
    fn set_power(&self, on: bool) -> Result<(), String>;
    fn set_brightness(&self, level: &str) -> Result<(), String>;
    fn set_background_rainbow(&self, on: bool) -> Result<(), String>;
    fn set_background_breath(&self, color: Color) -> Result<(), String>;
    fn set_background_christmas(&self, on: bool) -> Result<(), String>;
    fn set_background_listen_e131(&self, on: bool) -> Result<(), String>;
    fn set_background_listen_ddp(&self, on: bool) -> Result<(), String>;
    fn set_background_idle(&self, on: bool, timeout: Duration) -> Result<(), String>;
    fn is_idle_daemon_running(&self) -> bool;
    fn stop_idle_daemon(&self) -> Result<(), String>;
    fn set_stop(&self) -> Result<(), String>;
    fn restore_state(&self) -> Result<(), String>;
    fn set_profile_ec(&self, profile: PerfProfile) -> Result<(), String>;
}
