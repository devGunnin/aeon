#!/bin/zsh
# one.sh WEBREV : run the six changed browser cases one at a time at 1440 and 390 against web/ of WEBREV
cd $HOME/pr83/mut; git checkout -q $1 -- web
for t in images_are_pasted_dropped_and_removed a_refused_image_holds_the_message_and_its_reason_stays images_on_their_way_take_no_room_in_the_next_message a_file_gone_before_the_send_is_named a_preview_fits_its_limit_in_a_browser_without_webp an_operators_images_have_their_place_before_they_load; do
  for size in 1440,960 390,844; do
    dom=$(env -u TMPDIR DBUS_SYSTEM_BUS_ADDRESS=unix:path=/dev/null DBUS_SESSION_BUS_ADDRESS=unix:path=/dev/null chromium --headless --disable-gpu --allow-file-access-from-files --window-size=$size --dump-dom "file://$PWD/tests/web-ui.html#$t" 2>/dev/null)
    res=$(printf '%s' "$dom" | python3 -I -c 'import sys,re; m=re.search(r"<pre id=\"results\"[^>]*>([\s\S]*?)</pre>", sys.stdin.read()); print((m.group(1).strip().replace("\n"," | ")[:170]) if m else "NO RESULT")')
    echo "$1 $size $res"
  done
done
git checkout -q origin/aeon/5-chat-image-fixes -- web
