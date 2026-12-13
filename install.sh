#!/bin/bash
set -e

echo "1. Building Clevo-RGB project..."
cargo build --release

echo "2. Installing binary and configuring systemd (sudo privileges required)..."

sudo cp target/release/Clevo-RGB /usr/local/bin/

sudo tee /usr/local/bin/save-clevo-rgb-color.sh > /dev/null << 'EOF'
#!/bin/bash

INTENSITY_FILE="/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity"
SAVE_FILE="/var/lib/clevo-rgb-color"

if [ -f "$INTENSITY_FILE" ]; then
    cat "$INTENSITY_FILE" > "$SAVE_FILE"
fi
EOF

sudo chmod +x /usr/local/bin/save-clevo-rgb-color.sh

sudo tee /etc/systemd/system/tuxedo-keyboard-save.service > /dev/null << 'EOF'
[Unit]
Description=Save tuxedo_keyboard RGB color before shutdown
DefaultDependencies=no
After=local-fs.target
Before=shutdown.target reboot.target halt.target

[Service]
Type=oneshot
ExecStart=/usr/local/bin/save-clevo-rgb-color.sh

[Install]
WantedBy=shutdown.target reboot.target halt.target
EOF

sudo tee /etc/systemd/system/tuxedo-keyboard-restore.service > /dev/null << 'EOF'
[Unit]
Description=Restore tuxedo_keyboard RGB color on boot
After=systemd-modules-load.service

[Service]
Type=oneshot
ExecStart=/bin/sh -c '[ -f /var/lib/clevo-rgb-color ] && [ -f /sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity ] && cat /var/lib/clevo-rgb-color > /sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity'

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable tuxedo-keyboard-save.service
sudo systemctl enable tuxedo-keyboard-restore.service

sudo /usr/local/bin/save-clevo-rgb-color.sh

sudo tee /etc/udev/rules.d/99-tuxedo-keyboard.rules > /dev/null << 'EOF'
ACTION=="add", SUBSYSTEM=="leds", KERNEL=="rgb:kbd_backlight", RUN+="/bin/sh -c 'chgrp wheel /sys$devpath/multi_intensity /sys$devpath/brightness && chmod 664 /sys$devpath/multi_intensity /sys$devpath/brightness'"
EOF

echo "Clevo-RGB installation completed successfully!"
