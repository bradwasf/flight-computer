#!/usr/bin/env bash
# Record the TUI demo as a high-quality web video (docs/demo.mp4 + docs/demo.webm).
#
#   scripts/demo_video.sh        # needs vhs, ffmpeg, and a release build of fcc-tui
#
# VHS writes separate text and cursor layers at 2x DPR. They are composited, padded to the
# 1180x760 window that demo.tape uses (terminal background #171717), Lanczos-scaled to
# 1920x1236, and encoded as bt709 H.264 (fallback) and AV1 in WebM.
set -euo pipefail
cd "$(dirname "$0")/.."

frames=target/demo-frames
rm -rf "$frames"
vhs scripts/demo-web.tape

fps=30
filter="[0][1]overlay,pad=2360:1520:(ow-iw)/2:(oh-ih)/2:color=0x171717,\
scale=1920:1236:flags=lanczos+accurate_rnd+full_chroma_int,\
scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"
inputs=(-framerate "$fps" -i "$frames/frame-text-%05d.png" -framerate "$fps" -i "$frames/frame-cursor-%05d.png")
bt709=(-colorspace bt709 -color_primaries bt709 -color_trc bt709)

ffmpeg -y -loglevel error "${inputs[@]}" -filter_complex "$filter" -c:v libx264 -preset slow \
  -tune animation -crf 18 -profile:v high -g $((2 * fps)) "${bt709[@]}" -movflags +faststart docs/demo.mp4
ffmpeg -y -loglevel error "${inputs[@]}" -filter_complex "$filter" -c:v libsvtav1 -preset 4 -crf 30 \
  -svtav1-params tune=0 -g $((2 * fps)) "${bt709[@]}" docs/demo.webm
ls -lh docs/demo.mp4 docs/demo.webm
