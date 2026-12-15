"""Render an offline release benchmark report with embedded trial artifacts."""

import base64
import errno
import json
import stat
import tempfile
import zlib
from pathlib import Path


def _trial_artifacts(directory, trial_id):
    if not trial_id or trial_id in {".", ".."} or "\0" in trial_id:
        return []
    if Path(trial_id).name != trial_id:
        return []

    trial_directory = directory / trial_id
    assert trial_directory.parent == directory
    assert trial_directory.name == trial_id
    try:
        mode = trial_directory.lstat().st_mode
    except OSError as error:
        if error.errno in {errno.ENOENT, errno.ENAMETOOLONG}:
            return []
        raise
    if not stat.S_ISDIR(mode):
        return []
    return [
        path for path in sorted(trial_directory.iterdir()) if stat.S_ISREG(path.lstat().st_mode)
    ]


def _write_artifact(output, path, index):
    assert index >= 0
    compressor = zlib.compressobj(wbits=31)
    output.write(f'<script type="application/octet-stream" id="artifact-{index}">')
    remainder = b""
    with path.open("rb") as source:
        while chunk := source.read(128 * 1024):
            compressed = remainder + compressor.compress(chunk)
            boundary = len(compressed) - len(compressed) % 3
            output.write(base64.b64encode(compressed[:boundary]).decode("ascii"))
            remainder = compressed[boundary:]
    assert len(remainder) < 3
    output.write(base64.b64encode(remainder + compressor.flush()).decode("ascii"))
    output.write("</script>\n")


def diagnostics(path):
    if not path.is_file() or path.is_symlink():
        return {}
    try:
        results = json.loads(path.read_bytes())["results"]
        failures = [test for test in results["tests"] if test["status"] == "failed"]
        if not failures:
            return {}
        test = failures[0]
        reason = test.get("trace") or test.get("message") or ""
        return {"diagnostic": test["name"] + "\n" + str(reason)[-800:]}
    except (ValueError, KeyError, TypeError) as exc:
        return {"diagnostic": f"Cannot read verifier detail ({exc}). See grader-ctrf.json."}


def _write_report(output, template, run, directory):
    assert template.count("<!-- REPORT_ARTIFACTS -->") == 1
    assert template.count("<!-- REPORT_DATA -->") == 1
    start, tail = template.split("<!-- REPORT_ARTIFACTS -->")
    before_data, end = tail.split("<!-- REPORT_DATA -->")
    output.write(start)
    trials = []
    index = 0
    for trial in [*run["trials"], *run.get("prior_attempts", [])]:
        trial_id = trial["id"]
        details = {}
        files = []
        for path in _trial_artifacts(directory, trial_id):
            if path.name == "grader-ctrf.json":
                details = diagnostics(path)
            _write_artifact(output, path, index)
            files.append({"name": path.name, "index": index})
            index += 1
        row = {**trial, **details, "artifacts": files}
        if "effort" not in row and "effort" in run["config"]:
            row["effort"] = run["config"]["effort"]
        trials.append(row)
    split = len(run["trials"])
    payload = dict(run, trials=trials[:split], prior_attempts=trials[split:])
    data = json.dumps(payload, allow_nan=False, separators=(",", ":"))
    output.write(before_data)
    output.write(data.replace("<", r"\u003c"))
    output.write(end)


def render(run: dict, directory: Path) -> None:
    """Write report.html in the existing run directory."""
    template = Path(__file__).with_suffix(".html").read_text(encoding="utf-8")
    destination = directory / "report.html"
    assert destination.parent == directory
    with tempfile.NamedTemporaryFile(
        mode="w", encoding="utf-8", newline="\n", dir=directory, delete=False
    ) as output:
        temporary = Path(output.name)
        try:
            _write_report(output, template, run, directory)
            output.close()
            assert temporary.parent.resolve() == destination.parent.resolve()
            temporary.replace(destination)
        finally:
            temporary.unlink(missing_ok=True)
