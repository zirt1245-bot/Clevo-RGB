use nix::ioctl_readwrite;
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;

use crate::PerfProfile;

pub(crate) const DEVICE: &str = "/dev/clevo_ctl";

const CLEVO_CTL_IOC_MAGIC: u8 = 0xC7;
const CLEVO_CTL_EXEC_NR: u8 = 0x02;

const CLEVO_CMD_OPT: u32 = 0x79;
const CLEVO_CMD_OPT_SUB_SET_PERF_PROF: u32 = 0x19;

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct ClevoCtlCmd {
    cmd: u32,
    arg: u32,
    result: u32,
    reserved: u32,
}

ioctl_readwrite!(
    clevo_ctl_exec,
    CLEVO_CTL_IOC_MAGIC,
    CLEVO_CTL_EXEC_NR,
    ClevoCtlCmd
);

pub fn exec(cmd: u32, arg: u32) -> Result<u32, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(DEVICE)
        .map_err(|e| format!("Failed to open {}: {}", DEVICE, e))?;

    let mut data = ClevoCtlCmd {
        cmd,
        arg,
        ..Default::default()
    };

    unsafe {
        clevo_ctl_exec(file.as_raw_fd(), &mut data)
            .map_err(|e| format!("ioctl CLEVO_CTL_EXEC failed: {}", e))?;
    }

    Ok(data.result)
}

pub fn profile_ec(profile: PerfProfile) -> Result<(), String> {
    let arg = (CLEVO_CMD_OPT_SUB_SET_PERF_PROF << 24) | (profile as u32);
    exec(CLEVO_CMD_OPT, arg)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_profile_packs_subcommand_in_high_byte() {
        assert_eq!(
            (CLEVO_CMD_OPT_SUB_SET_PERF_PROF << 24) | (PerfProfile::Quiet as u32),
            0x1900_0000
        );
        assert_eq!(
            (CLEVO_CMD_OPT_SUB_SET_PERF_PROF << 24) | (PerfProfile::PowerSaving as u32),
            0x1900_0001
        );
        assert_eq!(
            (CLEVO_CMD_OPT_SUB_SET_PERF_PROF << 24) | (PerfProfile::Performance as u32),
            0x1900_0002
        );
        assert_eq!(
            (CLEVO_CMD_OPT_SUB_SET_PERF_PROF << 24) | (PerfProfile::Entertainment as u32),
            0x1900_0003
        );
    }
}
