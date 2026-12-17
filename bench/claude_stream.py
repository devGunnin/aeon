"""Recognize Claude's background task notification results in a CLI stream."""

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
