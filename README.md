# PR #167 review evidence

All runs were on an isolated `AEON_HOME` (`~/pr167-scratch/home`) against a daemon on `127.0.0.1:17999` started from the PR head `be5aac1` with the fake Tau. The packs were crafted with Python `tarfile`.

| Pack | Result |
| --- | --- |
| `symlink.tar` (`profile/global.md -> /etc/passwd`) | 400 "the pack holds a link" |
| `hardlink.tar` (`-> ../../../etc/passwd`) | 400 "the pack holds a link" |
| `pax.tar` (pax `path=p/profile/repos/../../x.md`) | previewed; listed as unread; nothing written |
| `priv.tar` (`../../escape.md`, `/abs/escape.md`, `profile/repos/../../../../escape2.md`, `profile/repos/..md`, `hooks/post-import.sh`; `allow_origin`, `max_agents`, `merge_authority`, `directives`) | every path unread, every key ignored; no file outside `profile/`; `merge_authority` row unchanged after merge and after overwrite |
| `auth.tar` (repo doc that rewords the existing grant and adds a second `### Standing Merge Authority`; global doc with a grant) | authority lines stripped; the grant stays byte-identical in both modes |
| `vision.tar` | one open Vision card; re-preview says `waiting`; Undo set the card to `withdrawn` |
| `xss.tar` (script, img onerror, iframe, autofocus form, `javascript:` link, hostile file name, `aeon` field, setting value and manifest key) | UI preview: 0 `on*` attributes, 0 `javascript:` links, no injected element, `alert` never called |

- Every preview left the profile files, settings and `merge_authority` byte-identical (sha256 and sqlite snapshot).
- Merge with `priv.tar` added 2 lines, removed none and changed no settings. Undo restored the snapshot exactly.
- Overwrite with `priv.tar` set `calm`, `max_session_turns=4294967295`, `merge_method`, `orchestrator_model` and `profile_updates=auto`, as the preview showed. Undo restored the snapshot exactly.
- An agent of this home (`AEON_AGENT` and `AEON_HOME` set) got 403 on `POST /pack`, `POST /import`, `POST /import/undo` and `DELETE /import`.
- `cargo test --lib pack`: 24 passed.
