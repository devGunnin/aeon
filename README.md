# Decision inbox, first set

Pictures for pull request 81. Every name is `VIEW-WIDTH-THEME.webp`, at 390, 768, 1440 and 2560 pixels, light and dark.

| Directory | Build | Data |
| --- | --- | --- |
| `before/` | `5534f60`, without the inbox | `scripts/demo.sh` with scripted agents |
| `after/chat`, `after/profile-page` | `d6f1b71`, the same work before it was rebased onto main | the same demo, with the inbox |
| the rest of `after/` and `motion/` | my build of 15:27 on 2026-12-15, before `d6f1b71` | the same demo, one card after the other |

The inbox's stylesheet in the 15:27 build is the one in `36c3aca`. One script changed after it: text half typed under a card that closes is kept.

`motion/` holds recordings of the page as it painted, taken from Chromium's screencast and played back at 30 frames per second.
