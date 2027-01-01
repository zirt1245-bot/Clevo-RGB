# Clevo-ctl

[![Build](https://github.com/zirt1245-bot/Clevo-ctl/actions/workflows/rust.yml/badge.svg)](https://github.com/zirt1245-bot/Clevo-ctl/actions/workflows/rust.yml)
[![Release](https://img.shields.io/github/v/release/zirt1245-bot/Clevo-ctl)](https://github.com/zirt1245-bot/Clevo-ctl/releases/latest)
[![License: MIT](https://img.shields.io/github/license/zirt1245-bot/Clevo-ctl)](LICENSE)

Small tool to control your single-zone keyboard backlight and performance profiles.

## What it does

- Set a solid color (red, green, blue, etc.)
- Turn the backlight on or off
- Adjust brightness (0-255 or percentages; 0 turns the backlight off)
- Run rainbow, breathing, and Christmas animations
- Fade out the backlight after keyboard inactivity
- Switch performance profiles
- Sync with OpenRGB via E1.31 or DDP protocols
- Stop active effects while keeping the daemon running in standby
- Stop any running effects

## Installation

### Option 1: Download a pre-built binary

Grab the latest release binary from the [Releases page](https://github.com/zirt1245-bot/Clevo-ctl/releases/latest).

**Linux:** the pre-built binary does not include the `clevo_ctl` kernel module. Install the module from the source tree via DKMS first (see [Linux](#linux)), then run:

```bash
curl -L https://github.com/zirt1245-bot/Clevo-ctl/releases/latest/download/Clevo-ctl-linux-x86_64 -o Clevo-ctl
chmod +x Clevo-ctl
sudo ./Clevo-ctl install
```

**Windows:** download `Clevo-ctl-windows-x86_64.exe` from the [latest release](https://github.com/zirt1245-bot/Clevo-ctl/releases/latest/download/Clevo-ctl-windows-x86_64.exe), optionally rename it to `Clevo-ctl.exe`, then from an elevated terminal (Run as administrator) in the download folder run:

```powershell
.\Clevo-ctl.exe install
```

### Option 2: Build from source

Requires the Rust toolchain:

```bash
git clone https://github.com/zirt1245-bot/Clevo-ctl.git
cd Clevo-ctl
cargo build --release
```

**Linux:**

```bash
sudo ./target/release/Clevo-ctl install
```

**Windows** (elevated terminal):

```powershell
.\target\release\Clevo-ctl.exe install
```

### What `install` does

- **Linux:** copies the binary to `/usr/local/bin/`, enables the `clevo_ctl` kernel module at boot, loads it now if needed, sets up a systemd service to restore the backlight state on boot, and enables systemd socket activation for the control daemon. The kernel module itself must be installed separately via DKMS (see [Linux](#linux)).
- **Windows:** copies the binary to `%ProgramFiles%\Clevo-ctl`, adds it to the system PATH, stores color state in `%ProgramData%\Clevo-ctl`, and registers a scheduled task to restore the last color on logon.

### Uninstall

**Linux:**

```bash
sudo Clevo-ctl uninstall
```

`uninstall` removes the binary and systemd units, but does not remove the DKMS kernel module. To remove the module as well:

```bash
VERSION=0.3.0
sudo dkms remove -m clevo-ctl-kernel -v "$VERSION" --all
```

**Windows** (elevated terminal):

```powershell
Clevo-ctl.exe uninstall
```

## Linux

The Linux backend uses a custom `clevo_ctl` kernel module located in the `kernel/` directory of this repository. The module is not built by `Clevo-ctl install`; install it via DKMS first. You need DKMS and kernel headers for your running kernel (for example, `linux-headers` on Arch Linux):

```bash
VERSION=0.3.0

sudo install -d "/usr/src/clevo-ctl-kernel-$VERSION"
sudo install -m 644 \
  kernel/Makefile \
  kernel/dkms.conf \
  kernel/clevo_ctl_main.c \
  kernel/clevo_ctl_uapi.h \
  "/usr/src/clevo-ctl-kernel-$VERSION/"

sudo dkms add -m clevo-ctl-kernel -v "$VERSION"
sudo dkms build -m clevo-ctl-kernel -v "$VERSION" -k "$(uname -r)"
sudo dkms install -m clevo-ctl-kernel -v "$VERSION" -k "$(uname -r)"
```

It may not work on other laptop models even if they expose the `CLEVO_GET` WMI interface.

To use `--idle` without root privileges, your user needs read access to `/dev/input/event*` (evdev). Add your user to the `input` group and log out and back in:

```bash
sudo usermod -aG input $USER
```

## Windows

Works on Clevo laptops through WMI. You need to run the program as Administrator.

## Device

Tested on **GIGABYTE G6X9KG** only, but should work on other Clevo-based devices with single-zone RGB keyboards that support the `CLEVO_GET` interface. Multi-zone and per-key RGB keyboards are not supported.

## Usage

```bash
# Set color by RGB or HEX values
Clevo-ctl led -c 255 100 50
Clevo-ctl led -c FFFFFF

# Set color by name (list all available names)
Clevo-ctl led --color red
Clevo-ctl led --list-colors

# Turn off
Clevo-ctl led --off

# Turn on
Clevo-ctl led --on

# Brightness (0-255 or 0-100%; 0 turns the backlight off)
Clevo-ctl led --brightness 128
Clevo-ctl led --brightness 50%

# Rainbow effect
Clevo-ctl led --rainbow

# Breathing effect
Clevo-ctl led --breath red

# Christmas effect
Clevo-ctl led --christmas

# Idle fade-out: wake on any key press, fade out after 5s of inactivity
Clevo-ctl led --idle

# Idle fade-out with custom timeout in seconds
Clevo-ctl led --idle 3

# Idle fade-out on top of another effect (controls only brightness)
Clevo-ctl led --idle 3 --breath red

# Stop effects and the idle daemon
Clevo-ctl --stop

# Listen for E1.31
Clevo-ctl led --e131

# Listen for DDP
Clevo-ctl led --ddp

# Change profile mode
Clevo-ctl --profile performance

# Put the daemon into standby (stop active effects, keep the daemon running)
Clevo-ctl --standby
```

## Notes

- **Performance Profiles:** Profile switching commands (quiet, power_saving, performance, entertainment) are sent directly to the Embedded Controller (EC) without hardware acknowledgment. Support depends on your laptop model and BIOS/EC firmware revision — unsupported modes may be silently ignored.
- **Idle Mode (`--idle`):** Controls backlight brightness only, so it works on top of any active static color or animation effect across both Linux and Windows.

## OpenRGB Integration

You can sync your keyboard backlight with OpenRGB using either the **DDP** or **E1.31** protocol.

### Option 1: DDP (Recommended)

1. Run `Clevo-ctl led --ddp` in listener mode.
2. Open **OpenRGB** and go to **Settings** -> **DDP Devices** (or **Add Device** -> **DDP**).
3. Add a new device with the following parameters:
   - **IP Address:** `127.0.0.1`
   - **Port:** `4048`
   - **LED Count:** `1`
   - **Timeout (ms):** `0`
4. Click **Save** and rescan devices to start controlling your keyboard from OpenRGB.

### Option 2: E1.31

1. Run `Clevo-ctl led --e131` in listener mode.
2. Open **OpenRGB** and go to **Settings** -> **E1.31 Devices**.
3. Add a new device with the following parameters:
   - **IP Address:** `127.0.0.1`
   - **Port:** `5568`
   - **Universe:** `1`
   - **Universe Size:** `510 or 512`
   - **Type:** `RGB`
4. Click **Save** and rescan devices to start controlling your keyboard from OpenRGB.

Tip: If you want third-party apps (such as Artemis or Aurora) to control your keyboard through OpenRGB, enable the SDK Server in OpenRGB as well.
