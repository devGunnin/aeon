# /usage and the Usage tab

Headless Chromium at 1440 × 1500 (phone: 390 wide) loaded a demo daemon started with
`--usage-every 0`. "Before" is `8bb2cfb`; "after" is this change.

| Screen | Before | After |
| --- | --- | --- |
| `/usage` in chat | ![Before: /usage goes to the orchestrator](before-chat-usage.png) | ![After: /usage answers with each provider's limits](after-chat-usage.png) |
| `#/usage` | ![Before: no Usage tab, the route falls back to Chat](before-usage-route.png) | ![After: Usage tab, light](after-usage-light.png) |

| After · dark | After · 30 days with hover | After · phone |
| --- | --- | --- |
| ![Usage tab, dark](after-usage-dark.png) | ![30 days, tooltips](after-usage-month-hover.png) | ![Usage tab, phone](after-usage-phone.png) |

The provider cards and the `/usage` answer are real readings from the operator's
Claude, Codex and agy accounts. In the 30-day shot, Claude had started rate limiting
the repeated checks made while taking screenshots, so its card shows the "Not available"
state with the reason. The spend bars and the weekly-limit history are synthetic,
seeded into a throwaway demo database, because a fresh install has no history yet.
