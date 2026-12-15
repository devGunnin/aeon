# Chat order during a long orchestrator turn

Headless Chromium loaded the web UI with mocked HTTP and WebSocket fixtures. These
fixtures copy the 2026-12-14 chat. The orchestrator's turn started at 01:40 to answer
"tables every hour". The turn is still running `sleep 3600`. Two operator messages and
one event arrived after the turn started. "Before" is `f72d212`; "after" is this change.

| Before | After |
| --- | --- |
| ![Before](before-chat.png) | ![After](after-chat.png) |

Before, the running turn always appeared at the bottom of the chat. Messages sent after
the turn started were inserted above it. After this change, the turn stays after the
message that started it, and later messages appear below it in the order they were
sent. When the turn ends, its reply is placed in id order, which is the order a reload
shows. The phone layout uses the same order: ![After, phone](after-chat-phone.png).
