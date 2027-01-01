#!/bin/sh
# Cuts the README's pictures out of the screenshots of the desktop tests.
#   docs/images/update.sh FOLDER
# FOLDER holds vm-results of arch-kde, arch-gnome and debian-13-xfce. Needs ImageMagick.
set -eu
results=$1
cd "$(dirname "$0")"
cut() { # result, screenshot, WIDTHxHEIGHT+X+Y, picture
    magick "$(find "$results" -path "*$1/*-$2.png" | head -1)" -crop "$3" +repage -strip -colors 256 "$4.png"
    echo "$4.png"
}
cut arch-kde popup-available 460x500+820+300 plasma-available
cut arch-kde popup-in-use 460x500+820+300 plasma-in-use
cut arch-kde popup-hidden 460x500+820+300 plasma-hidden
cut arch-gnome quick-settings-available 408x290+872+0 gnome-available
cut arch-gnome quick-settings-hidden 408x290+872+0 gnome-hidden
cut arch-gnome notification-in-use 560x220+360+0 gnome-in-use
cut debian-13-xfce available 150x30+1130+0 xfce-available
cut debian-13-xfce hidden 150x30+1130+0 xfce-hidden
