# Web demo video: same session as demo.tape, captured as 30 fps PNG layers (VHS renders at
# 2x device pixel ratio) so scripts/demo_video.sh can composite and encode a sharp 1080p clip.
Output "target/demo-frames/"
Set Shell bash
Set FontSize 13
Set Width 1180
Set Height 760
Set Padding 8
Set Framerate 30

Hide
Type "./target/release/fcc-tui --n 4"
Enter
Show
Sleep 6s
Type "3"
Sleep 500ms
Type "k"
Sleep 4s
Type "r"
Sleep 4s
Type "2"
Sleep 500ms
Type "c"
Sleep 3s
Type "4"
Sleep 500ms
Type "p"
Sleep 3500ms
Type "p"
Sleep 4s
Hide
Type "q"
