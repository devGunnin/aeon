"""Recognize Claude's background task notification replay in a CLI stream."""

import json

CLAUDE = (
    "input_tokens",
    "output_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
)


def notification_origin(event):
    origin = event.get("origin")
    return isinstance(origin, dict) and origin.get("kind") == "task-notification"


def notification_result(event):
    session = event.get("session_id")
    usage = event.get("usage")
    # A notification can include nonzero lifetime usage and cost from an earlier turn.
    return (
        event.get("type") == "result"
        and event.get("subtype") == "success"
        and event.get("parent_tool_use_id") is None
        and isinstance(session, str)
        and bool(session)
        and notification_origin(event)
        and event.get("is_error") is False
        and type(event.get("num_turns")) is int
        and event["num_turns"] == 0
        and event.get("duration_api_ms") == 0
        and event.get("model_usage_since_last_result") == {}
        and isinstance(usage, dict)
        and all(type(usage.get(key, 0)) is int and usage.get(key, 0) == 0 for key in CLAUDE)
    )


class ClaudeReplayError(ValueError):
    """A fixed diagnostic safe to report without the stream payload."""


def init_fields(event):
    return json.dumps(
        {key: value for key, value in event.items() if key not in {"uuid", "written_at"}},
        sort_keys=True,
    )


class ClaudeReplay:
    """Check the notification, init, notification result, replayed init and work result."""

    def __init__(self, *, require_init=False, allow_replay=True):
        self.require_init = require_init
        self.allow_replay = allow_replay
        self.session = None
        self.notification_session = None
        self.initialization = None
        self.awaiting_replay = False
        self.work_result = False

    def accept(self, event):
        """Return whether the normal stream reader should process this record."""
        session = event.get("session_id")
        primary = not event.get("parent_tool_use_id")
        tag = event["type"]
        subtype = event.get("subtype")
        if self.initialization is not None:
            if self.awaiting_replay:
                if init_fields(event) != self.initialization:
                    raise ClaudeReplayError("Claude init changed after notification result")
                self.initialization = None
                self.awaiting_replay = False
            else:
                if not notification_result(event):
                    raise ClaudeReplayError("Expected zero-turn Claude notification result")
                if session != self.session:
                    raise ClaudeReplayError("Claude notification result session mismatch")
                self.awaiting_replay = True
            return False

        if tag == "system" and self.session is None:
            if subtype == "task_notification" and primary:
                if not self.allow_replay:
                    raise ClaudeReplayError("Claude notification before fresh init")
                if (
                    not isinstance(session, str)
                    or not session
                    or self.notification_session not in (None, session)
                ):
                    raise ClaudeReplayError("Invalid Claude pre-init notification session")
                self.notification_session = session
                return False
            if subtype == "init":
                if self.notification_session is not None:
                    if self.notification_session != session:
                        raise ClaudeReplayError("Claude pre-init notification session mismatch")
                    self.initialization = init_fields(event)
                self.session = session
        elif tag == "result" and primary:
            if self.session is None and (
                self.require_init or self.notification_session is not None
            ):
                raise ClaudeReplayError("Claude primary result before init")
            if self.notification_session is not None:
                if self.work_result:
                    raise ClaudeReplayError("Extra Claude primary result after notification replay")
                if session != self.session:
                    raise ClaudeReplayError(
                        "Claude work result session mismatch after notification replay"
                    )
                turns = event.get("num_turns")
                if (
                    event.get("parent_tool_use_id") is not None
                    or notification_origin(event)
                    or type(turns) is not int
                    or turns <= 0
                ):
                    raise ClaudeReplayError("Invalid Claude work result after notification replay")
                self.work_result = True
        return True

    def finish(self):
        if self.initialization is not None:
            if self.awaiting_replay:
                raise ClaudeReplayError("Missing Claude init after notification result")
            raise ClaudeReplayError("Missing zero-turn Claude notification result")
        if self.notification_session is not None and not self.work_result:
            raise ClaudeReplayError("Missing Claude work result after notification replay")
