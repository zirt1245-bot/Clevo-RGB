use nix::{ioctl_read, ioctl_write_ptr};
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;

use crate::PerfProfile;

pub(crate) const TUXEDO_IO: &str = "/dev/tuxedo_io";

const _MAGIC_READ_CL: u8 = 0xEC + 1;
const MAGIC_WRITE_CL: u8 = 0xEC + 2;

// Генерируем функции-обертки (используем *const i32 / *mut i32, чтобы размер в коде ioctl был 8 байт)
ioctl_read!(r_cl_faninfo1, _MAGIC_READ_CL, 0x10, *mut i32);
ioctl_write_ptr!(w_cl_fanspeed, MAGIC_WRITE_CL, 0x10, *const i32);
ioctl_write_ptr!(w_cl_fanauto, MAGIC_WRITE_CL, 0x11, *const i32);
ioctl_write_ptr!(w_cl_perf_profile, MAGIC_WRITE_CL, 0x15, *const i32);

pub fn profile_ec(profile: PerfProfile) -> Result<(), String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(TUXEDO_IO)
        .map_err(|e| format!("Failed to open: {}", e))?;

    let profile_id = profile as i32;

    unsafe {
        w_cl_perf_profile(
            file.as_raw_fd(),
            &profile_id as *const i32 as *const *const i32,
        )
        .map_err(|e| format!("Error ioctl: {}", e))?;
    }
    Ok(())
}
