# PR mentions in chat link to GitHub instead of Aeon items

Headless Chromium loaded the web UI with mocked HTTP fixtures containing both Aeon item
references (`#142`, `#153`) and pull request mentions (`PR #54`, `pull request #54`, and
existing GitHub PR links). "Before" is `3a922aa`; "after" is this change.

| Before | After |
| --- | --- |
| ![Before](before-chat.png) | ![After](after-chat.png) |

Before, every `#N` token became an Aeon item link (`#/item/54`), including `#54` inside
`PR #54` and `pull request #54` in both event notices and orchestrator replies. After this
change, `PR #54` and `pull request #54` link to the GitHub PR when the repository is known
(and stay plain text otherwise), existing GitHub PR links keep linking to GitHub, and
plain item references such as `#153` continue linking to Aeon items.
