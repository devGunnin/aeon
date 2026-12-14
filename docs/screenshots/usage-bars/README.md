# Usage bars colored by pace

Headless Chromium at 1440 × 1000 (phone: 390 wide), with mocked API replies driving the
real UI code. "Before" is `6687510`; "after" is this change. The data is synthetic and
shows every state: on pace, at risk, nearly out and out. The chat text and the tab's
`status` and `note` were produced by the daemon's own `quota::text` and `quota::overview`.

| Screen | Before | After |
| --- | --- | --- |
| `/usage` in chat · light | ![Before: /usage, light](before-chat-light.png) | ![After: /usage, light](after-chat-light.png) |
| `/usage` in chat · dark | ![Before: /usage, dark](before-chat-dark.png) | ![After: /usage, dark](after-chat-dark.png) |
| Usage tab · light | ![Before: Usage tab, light](before-usage-light.png) | ![After: Usage tab, light](after-usage-light.png) |
| Usage tab · dark | ![Before: Usage tab, dark](before-usage-dark.png) | ![After: Usage tab, dark](after-usage-dark.png) |

| After · tab on a phone | After · `/usage` on a phone, dark |
| --- | --- |
| ![Usage tab, phone](after-usage-phone.png) | ![/usage, phone, dark](after-chat-phone.png) |
