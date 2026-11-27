#!/usr/bin/env bash
# Installs the Debian/Ubuntu system packages GPUI needs to build the desktop
# app on Linux (X11 + Wayland, fontconfig/freetype, Vulkan).
# Used by CI; also handy on a fresh Linux dev machine.
set -euo pipefail

packages=(
  libxkbcommon-dev
  libxkbcommon-x11-dev
  libwayland-dev
  libx11-xcb-dev
  libfontconfig1-dev
  libfreetype6-dev
  libvulkan-dev
  pkg-config
)

sudo=""
if [ "$(id -u)" -ne 0 ]; then sudo="sudo"; fi

$sudo apt-get update -qq
$sudo apt-get install -y -qq --no-install-recommends "${packages[@]}"
