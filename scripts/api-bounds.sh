#!/bin/sh
# Usage: api-bounds.sh PORT   (run in a directory holding the sample files made by make-samples.py)
H=http://127.0.0.1:${1:-7431}
t(){ echo "-- $1"; shift; curl -s -m 200 -w " [%{http_code}] %{time_total}s\n" "$@" | cut -c1-200; }
t "preview 6,000,000"  -F text=x -F "image=@tiny.png;filename=a.png" -F "preview=@pv6000000.png;filename=p" $H/api/chat/images
t "preview 6,000,001"  -F text=x -F "image=@tiny.png;filename=a.png" -F "preview=@pv6000001.png;filename=p" $H/api/chat/images
t "preview 30,000,000" -F text=x -F "image=@tiny.png;filename=a.png" -F "preview=@pv30m.png;filename=p" $H/api/chat/images
t "image 20,000,000"   -F text=x -F "image=@img20m.png;filename=a.png" $H/api/chat/images
t "image 20,000,001"   -F text=x -F "image=@img20m1.png;filename=a.png" $H/api/chat/images
t "12000x10000 (120 MP)" -F text=x -F "image=@mp120.png;filename=a.png" $H/api/chat/images
t "12001x10000"        -F text=x -F "image=@mp120p1.png;filename=a.png" $H/api/chat/images
args=""; for i in 1 2 3 4 5 6 7 8; do args="$args -F image=@tiny.png;filename=i$i.png"; done
t "8 images" -F text=x $args $H/api/chat/images
t "9 images" -F text=x $args -F "image=@tiny.png;filename=i9.png" $H/api/chat/images
python3 -I -c "print('T'*5_000_000)" > text5m.txt
t "TEXT 5 MB + one tiny image (the plain /api/chat route allows 2 MB)" -F "text=<text5m.txt" -F "image=@tiny.png;filename=a.png" $H/api/chat/images
python3 -I -c "print('T'*40_000_000)" > text40m.txt
t "TEXT 40 MB + one tiny image" -F "text=<text40m.txt" -F "image=@tiny.png;filename=a.png" $H/api/chat/images
python3 -I -c "import json;print(json.dumps({'text':'T'*5_000_000}))" > json5m.json
t "plain /api/chat, 5 MB text" -H 'content-type: application/json' --data-binary @json5m.json $H/api/chat
