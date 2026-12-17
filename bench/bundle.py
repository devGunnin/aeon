"""Stage only the selected Linux executables and their runtime dependencies."""

import hashlib
import re
import shutil
import ssl
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
SHIPPED = "aeon-shipped"


def executable(command):
    path = shutil.which(command)
    if not path:
        raise FileNotFoundError(f"Missing executable: {command}")
    return Path(path).resolve()


def output(*args):
    return subprocess.check_output(args, text=True, timeout=20).strip()


def fingerprint(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def portable_copy(source, directory, name):
    target = directory / name
    assert source.is_file() and not target.exists()
    shutil.copy2(source, target)
    deps = output("ldd", source)
    if "statically linked" in deps:
        return
    loader = Path(output("patchelf", "--print-interpreter", source))
    if "not found" in deps or not loader.is_file():
        raise ValueError(f"Missing dependencies for {source}: {deps}")
    shutil.copy2(loader, directory)
    for library in re.findall(r"=> (/\S+)", deps):
        shutil.copy2(library, directory)
    subprocess.run(
        [
            "patchelf",
            "--set-interpreter",
            f"/tools/{loader.name}",
            "--force-rpath",
            "--set-rpath",
            "/tools",
            target,
        ],
        check=True,
    )


def stage(directory, aeon, tau, engines=("claude-code", "codex"), shipped=None):
    programs = {
        "aeon": aeon,
        **({SHIPPED: shipped} if shipped else {}),
        "tau": tau,
        "git": "git",
        **{name: name for name in (e.removesuffix("-code") for e in engines)},
    }
    versions = {}
    for name, command in programs.items():
        path = executable(command)
        versions[name] = output(path, "--version")
        versions[name + " SHA256"] = fingerprint(path)
        if name in ("codex", "claude"):
            shutil.copy2(path, directory / f"{name}.bin")
            if name == "codex":
                for binary in ("codex-code-mode-host", "codex-exec-server"):
                    if (path.parent / binary).is_file():
                        shutil.copy2(path.parent / binary, directory)
            shutil.copy2(HERE / "record.sh", directory / name)
        elif name == "tau":
            portable_copy(path, directory, "tau.bin")
            shutil.copy2(HERE / "pin_tau.py", directory / "tau")
        else:
            portable_copy(path, directory, name)
    shutil.copy2(ssl.get_default_verify_paths().cafile, directory / "ca.pem")
    for script in (
        "egress.py",
        "agent.py",
        "journal.py",
        "usage.py",
        "claude_stream.py",
        "start.sh",
    ):
        shutil.copy2(HERE / script, directory)
    assert set(programs) <= versions.keys()
    assert not (directory / ".git").exists()
    directory.chmod(0o755)
    return versions
