#!/bin/bash
set -e

echo "1. Building Clevo-RGB project..."
cargo build --release

echo "2. Installing binary and configuring permissions (sudo privileges required)..."
sudo cp target/release/Clevo-RGB /usr/local/bin/

sudo touch /var/lib/clevo-rgb-color
sudo chgrp wheel /var/lib/clevo-rgb-color
sudo chmod 664 /var/lib/clevo-rgb-color

INTENSITY_FILE="/sys/devices/platform/tuxedo_keyboard/leds/rgb:kbd_backlight/multi_intensity"
if [ ! -s /var/lib/clevo-rgb-color ] && [ -f "$INTENSITY_FILE" ]; then
    cat "$INTENSITY_FILE" | sudo tee /var/lib/clevo-rgb-color > /dev/null
fi

echo "3. Configuring systemd restore service and udev rules..."
sudo tee /etc/systemd/system/tuxedo-keyboard-restore.service > /dev/null << 'EOF'
[Unit]
Description=Restore tuxedo_keyboard RGB color on boot
After=systemd-modules-load.service

[Service]
Type=oneshot
ExecStart=/usr/local/bin/Clevo-RGB --restore

[Install]
WantedBy=multi-user.target
EOF

sudo systemctl daemon-reload
sudo systemctl enable tuxedo-keyboard-restore.service

sudo tee /etc/udev/rules.d/99-tuxedo-keyboard.rules > /dev/null << 'EOF'
ACTION=="add", SUBSYSTEM=="leds", KERNEL=="rgb:kbd_backlight", RUN+="/bin/sh -c 'chgrp wheel /sys$devpath/multi_intensity /sys$devpath/brightness && chmod 664 /sys$devpath/multi_intensity /sys$devpath/brightness'"
EOF

sudo udevadm control --reload-rules

echo "Clevo-RGB installation completed successfully!"
