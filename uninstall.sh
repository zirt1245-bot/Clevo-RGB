#!/bin/bash
set -e

echo "1. Disabling and removing systemd services (sudo privileges required)..."

sudo systemctl disable --now tuxedo-keyboard-save.service 2>/dev/null || true
sudo systemctl disable --now tuxedo-keyboard-restore.service 2>/dev/null || true

sudo rm -f /etc/systemd/system/tuxedo-keyboard-save.service
sudo rm -f /etc/systemd/system/tuxedo-keyboard-restore.service
sudo systemctl daemon-reload

echo "2. Removing installed files and udev rule..."

sudo rm -f /usr/local/bin/Clevo-RGB
sudo rm -f /usr/local/bin/save-clevo-rgb-color.sh
sudo rm -f /var/lib/clevo-rgb-color
sudo rm -f /etc/udev/rules.d/99-tuxedo-keyboard.rules

sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=leds

echo "Clevo-RGB uninstallation completed successfully!"
