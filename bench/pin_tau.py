#!/usr/bin/env -S python3 -I
"""Apply the trial pin before Tau registers a job and selects a provider."""

import logging
import os
import sys
import uuid
from pathlib import Path


def pinned_run(args):
    pin = {
        "--engine": os.environ["TRIAL_ENGINE"],
        "--model": os.environ["TRIAL_MODEL"],
        "--effort": os.environ["TRIAL_EFFORT"],
    }
    assert pin["--engine"] in ("claude-code", "codex")
    assert all(pin.values())
    requested = {}
    forwarded = []
    rest = iter(args)
    for arg in rest:
        if arg == "--":
            forwarded.extend([arg, *rest])
            break
        if arg == "--detach" or not arg.startswith("--"):
            forwarded.append(arg)
            continue
        flag, equals, value = arg.partition("=")
        if not equals:
            value = next(rest, None)
            if value is None:
                sys.exit(f"tau run: {flag} needs a value")
        if flag in pin:
            requested[flag] = value
        else:
            forwarded.append(f"{flag}={value}")

    if requested != pin:
        # Match a corrected request to the registration even when Tau would assign the ID.
        name = os.environ.setdefault("TAU_NAME", uuid.uuid4().hex)
        settings = " ".join(requested.get(key, "(unset)") for key in pin)
        warning = f"{name} requested {settings}"
        path = Path(os.environ.get("TRIAL_LOG", "/trial/logs")) / "mismatch.txt"
        try:
            with path.open("a", encoding="utf-8", errors="backslashreplace") as log:
                print(warning, file=log)
        except OSError as exc:
            logging.getLogger(__name__).warning("%s (cannot write %s: %s)", warning, path, exc)
    flags = [f"{key}={value}" for key, value in pin.items()]
    return flags + forwarded


if __name__ == "__main__":
    binary = Path(__file__).with_name("tau.bin")
    args = sys.argv[1:]
    if args[:1] == ["run"]:
        args = ["run", *pinned_run(args[1:])]
    os.execv(binary, [str(binary), *args])
