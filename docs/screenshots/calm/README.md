# Calm mode only changes chat replies

Headless Chromium at 1440 × 900 loaded the web UI with mocked HTTP and WebSocket
fixtures. Three agents are working: the orchestrator is thinking, #41 runs a tool
with a helper and #42 is thinking. "Before" is `35974ba`; "after" is this change.

| Screen | Before · calm on | After · calm on | After · calm off |
| --- | --- | --- | --- |
| Chat and live work | ![Chat before, calm on](before-calm-on-chat.png) | ![Chat after, calm on](after-calm-on-chat.png) | ![Chat after, calm off](after-calm-off-chat.png) |
| Agents | ![Agents before, calm on](before-calm-on-agents.png) | ![Agents after, calm on](after-calm-on-agents.png) | ![Agents after, calm off](after-calm-off-agents.png) |

Before, calm mode hid the activity signals, activity lines and usage. It also replaced
the orchestrator's streamed draft with "Working." and stopped all animation. After the
change, calm on and calm off differ only in the 30 × 18 px Calm switch.
