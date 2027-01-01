#!/usr/bin/env bash
# Installs xterm and an X server that draws to no screen, for run.sh beside
# this file. For a runner of CI: it changes the system it runs on.
#
# The packages come from a mirror that is slow or down at times. Nothing was
# compared then, and a red job without a word about it looks as if termlens
# drew something wrong. So the download is tried three times, and then this
# says whose fault it is.
# Usage: tools/xterm-compare/install-xterm.sh
#   INSTALL_PAUSE   seconds to wait before another try (20)
set -euo pipefail

packages=(xterm xvfb xauth xfonts-base)
pause="${INSTALL_PAUSE:-20}"

apt_install() {
  sudo timeout 120 apt-get install -y --no-install-recommends "$@" "${packages[@]}"
}

for try in 1 2 3; do
  if [ "$try" -gt 1 ]; then
    echo "::warning::the packages for xterm did not arrive; once more in $pause s (try $try of 3)"
    sleep "$pause"
    # An old list can name a version that the mirror no longer has.
    sudo timeout 120 apt-get update || true
  fi
  # Apart from the installation: one that the time limit cuts short would
  # leave packages half installed.
  if apt_install --download-only; then
    apt_install --no-download
    exit
  fi
done

echo "::error title=xterm could not be installed::The package mirror did not deliver it in three tries." \
  "Nothing was compared, so this says nothing about termlens. Run the job again."
exit 1
