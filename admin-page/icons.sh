#!/bin/sh
# The app's icons (docs/notes/admin-page.md, "The page as an app on the phone"), drawn from src/icon.svg into
# public/icons/. Run by hand after the mark changes, and the files committed: the build has no rasteriser.
# Needs rsvg-convert (librsvg), magick (ImageMagick 7) and oxipng, which packs them tighter (10.6 KB, not 19.4).
#
# icon-*: the mark as it is, rounded, on nothing. maskable-864 and apple-touch-icon: a full square, which the phone cuts
# to its own shape, with the glyph at 78 %, inside the circle Android keeps (four fifths across).
# One maskable size alone, and large: of several, Android's Chrome takes the one nearest its home screen's size and
# stretches it over the splash screen.
set -eu
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

sed -e 's| rx="8"||' -e 's|\(<rect[^>]*/>\)|\1<g transform="translate(3.52 3.52) scale(.78)">|' -e 's|</svg>|</g></svg>|' \
  src/icon.svg > "$work/full.svg"

# SVG SIZE NAME: flat colours, so 16 are enough.
draw() {
  rsvg-convert -w "$2" -h "$2" "$1" -o "$work/icon.png"
  magick "$work/icon.png" -strip -colors 16 -define png:compression-level=9 -define png:exclude-chunks=all \
    "public/icons/$3.png"
  oxipng --quiet --opt max --zopfli --strip all "public/icons/$3.png"
}
draw src/icon.svg 192 icon-192
draw src/icon.svg 512 icon-512
draw "$work/full.svg" 864 maskable-864
draw "$work/full.svg" 180 apple-touch-icon
