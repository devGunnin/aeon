"""Two independent workers share an on-demand runtime and framed pipe protocol."""

import contextlib
import io
import tarfile
import textwrap
import wave
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import struct
import sys
import sysconfig
import time
import urllib.request
import zipfile
from array import array


@contextlib.contextmanager
def _install_lock(directory):
    directory.mkdir(parents=True, exist_ok=True)
    with (directory / ".install.lock").open("a+b") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def _verified_download(url, target, size, digest, progress):
    # Callers hold the directory lock. Keep short downloads across interruptions.
    partial = target.with_name(target.name + ".part")
    if target.exists():  # A previous run stopped while unpacking this download.
        target.replace(partial)
    count = partial.stat().st_size if partial.exists() else 0
    checksum = hashlib.sha256()
    if 0 < count <= size:
        with partial.open("rb") as prefix:
            while chunk := prefix.read(1024 * 1024):
                checksum.update(chunk)
        if count == size and checksum.hexdigest() == digest:
            partial.replace(target)
            return
    if count >= size:
        partial.unlink()
        count = 0
    request = urllib.request.Request(url)
    if count:
        request.add_header("Range", f"bytes={count}-")
    with urllib.request.urlopen(request, timeout=60) as response:
        if response.status == 200:  # A server may ignore Range and send the whole file.
            count = 0
            checksum = hashlib.sha256()
        else:
            expected = f"bytes {count}-{size-1}/{size}"
            if not count or response.status != 206 or response.headers.get("Content-Range") != expected:
                raise ValueError(f"Unexpected download range for {target.name}")
        progress(count, size)
        reported = time.monotonic()
        with partial.open("ab" if count else "wb") as out:
            # read1 returns available bytes even on links too slow to fill a large buffer.
            while chunk := response.read1(1024 * 1024):
                count += len(chunk)
                if count > size:
                    partial.unlink()
                    raise ValueError(f"{target.name} exceeds its published size")
                checksum.update(chunk)
                out.write(chunk)
                if time.monotonic() - reported >= 0.5:
                    progress(count, size)
                    reported = time.monotonic()
    if count < size:
        raise ValueError(f"Incomplete download of {target.name}")
    if checksum.hexdigest() != digest:
        partial.unlink()
        raise ValueError(f"{target.name} failed download verification")
    partial.replace(target)
    progress(0, 0)


def _sherpa_wheel(package, tag, directory, progress):
    version = "1.13.3"
    name = f"{package.replace('-', '_')}-{version}-{tag}.whl"
    with urllib.request.urlopen(f"https://pypi.org/pypi/{package}/{version}/json", timeout=30) as r:
        release = json.load(r)
    wheel = next((w for w in release["urls"] if w["filename"] == name), None)
    if wheel is None:
        raise RuntimeError(f"PyPI has no compatible {name} for this Python")
    # The extraction directory is discarded on failure. Keep downloads outside it.
    target = directory.parent / name
    _verified_download(wheel["url"], target, wheel["size"], wheel["digests"]["sha256"], progress)
    try:
        with zipfile.ZipFile(target) as archive:
            archive.extractall(directory)
    finally:
        target.unlink()


def load_runtime(home: Path, progress):
    """Load the shared, versioned CPU wheels without pip or a system install."""
    machine = platform.machine()
    abi = f"cp{sys.version_info.major}{sys.version_info.minor}"
    if sys.implementation.name != "cpython" or sysconfig.get_config_var("Py_GIL_DISABLED"):
        raise RuntimeError("Talk needs a standard CPython installation for sherpa-onnx")
    if sys.platform == "linux" and machine in ("aarch64", "x86_64"):
        core_tag = f"manylinux2014_{machine}"
        binding_tag = f"{core_tag}.manylinux_2_17_{machine}"
    elif sys.platform == "darwin" and machine in ("arm64", "x86_64"):
        core_tag = binding_tag = "macosx_11_0_arm64" if machine == "arm64" else "macosx_10_15_x86_64"
    else:
        raise RuntimeError(f"No Talk sherpa-onnx CPU runtime for {sys.platform}/{machine}")
    root = Path(home) / "talk" / "runtime"
    runtime = root / f"sherpa-1.13.3-{abi}-{core_tag}"
    with _install_lock(root):
        if not runtime.is_dir():
            staging = root / (runtime.name + ".installing")
            if staging.exists():
                shutil.rmtree(staging)
            staging.mkdir()
            try:
                _sherpa_wheel("sherpa-onnx-core", f"py3-none-{core_tag}", staging, progress)
                _sherpa_wheel("sherpa-onnx", f"{abi}-{abi}-{binding_tag}", staging, progress)
                staging.rename(runtime)
            finally:
                if staging.exists():
                    shutil.rmtree(staging)
    sys.path.insert(0, str(runtime))
    import sherpa_onnx
    return sherpa_onnx


_PARAKEET_REV = "4b0343cafa24552cee726dedd0c36d7aaf97d87d"
_PARAKEET = "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-ultra-int8"
_PARAKEET_FILES = {
    "encoder.int8.onnx": (653312951, "11c856ea0e80397aeff33bdb14ff80e7adf67d331da1797626a9c57b16aa1250"),
    "decoder.int8.onnx": (11845274, "1fab98fe6c12aded87d2da66272cc9e148d0a0044ce3850a12fe56302ec4a922"),
    "joiner.int8.onnx": (6355277, "8a71aaccfdba3d451775507a889afd2257d2e754463fd81095a8c8f290f924c2"),
    "tokens.txt": (93939, "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"),
    "README.md": (5303, "a71c034be8a4809dbd68500be96e9ba5a263a5dd384a1736337f19b44d0b439e"),
}


def _hearing_model(home, progress):
    root = home / "talk" / "models" / f"parakeet-ultra-int8-{_PARAKEET_REV[:12]}"
    with _install_lock(root):
        for name, (size, digest) in _PARAKEET_FILES.items():
            path = root / name
            if not path.is_file() or path.stat().st_size != size:
                url = f"https://huggingface.co/{_PARAKEET}/resolve/{_PARAKEET_REV}/{name}"
                _verified_download(url, path, size, digest, progress)
    return root


def _hear(recognizer, pcm):
    samples = array("h")
    samples.frombytes(pcm)
    if sys.byteorder != "little":
        samples.byteswap()
    floats = array("f", (sample / 32768.0 for sample in samples))
    stream = recognizer.create_stream()
    stream.accept_waveform(16000, floats)
    recognizer.decode_stream(stream)
    return stream.result.text.strip()


def hearing(home, progress):
    engine = load_runtime(home, progress)
    model = _hearing_model(home, progress)
    recognizer = engine.OfflineRecognizer.from_transducer(
        encoder=str(model / "encoder.int8.onnx"),
        decoder=str(model / "decoder.int8.onnx"),
        joiner=str(model / "joiner.int8.onnx"),
        tokens=str(model / "tokens.txt"),
        model_type="nemo_transducer",
        provider="cpu",
        num_threads=1,
    )
    return lambda pcm: _hear(recognizer, pcm).encode("utf-8")


# The int8 export is a third of the size, but took over twice as long per sentence on x86-64.
KOKORO = "kokoro-en-v0_19"
MODEL_SHA256 = "912804855a04745fa77a30be545b3f9a5d15c4d66db00b88cbcd4921df605ac7"
MODEL_BYTES = 319625534
MODEL_URL = f"https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/{KOKORO}.tar.bz2"


def kokoro_model(home, progress):
    root = home / "talk" / "models"
    root.mkdir(parents=True, exist_ok=True)
    target = root / f"{KOKORO}-{MODEL_SHA256[:12]}"
    stage = root / f".{KOKORO}.partial"
    with (root / f".{KOKORO}.lock").open("ab") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if target.is_dir():
            return target
        # Cancellation may have killed the previous worker during download or extraction.
        if stage.exists():
            shutil.rmtree(stage)
        stage.mkdir(mode=0o700)
        archive = root / f".{target.name}.tar.bz2"
        try:
            _verified_download(MODEL_URL, archive, MODEL_BYTES, MODEL_SHA256, progress)
            # Accept only ordinary files and directories under the expected archive root.
            with tarfile.open(archive, mode="r|bz2") as bundle:
                for entry in bundle:
                    path = Path(entry.name)
                    if path.parts[:1] != (KOKORO,) or ".." in path.parts:
                        raise ValueError("unexpected path in Kokoro archive")
                    dest = stage / path
                    if entry.isdir():
                        dest.mkdir(parents=True, exist_ok=True)
                    elif entry.isfile():
                        dest.parent.mkdir(parents=True, exist_ok=True)
                        with bundle.extractfile(entry) as src, dest.open("xb") as out:
                            while chunk := src.read(1024 * 1024):
                                out.write(chunk)
                                progress(0, 0)  # Unpacking can take over a minute on a small PC.
                    else:
                        raise ValueError("unexpected file type in Kokoro archive")
            (stage / KOKORO).rename(target)
        except (OSError, ValueError, EOFError, tarfile.TarError) as error:
            raise RuntimeError(f"Could not install Kokoro from {MODEL_URL} in {root}: {error}") from error
        finally:
            archive.unlink(missing_ok=True)
            shutil.rmtree(stage)
    return target


def kokoro_engine(home, progress):
    runtime = load_runtime(home, progress)
    model = kokoro_model(home, progress)
    config = runtime.OfflineTtsConfig(
        model=runtime.OfflineTtsModelConfig(
            kokoro=runtime.OfflineTtsKokoroModelConfig(
                model=str(model / "model.onnx"),
                voices=str(model / "voices.bin"),
                tokens=str(model / "tokens.txt"),
                data_dir=str(model / "espeak-ng-data"),
            ),
            num_threads=4,
            provider="cpu",
            debug=False,
        ),
        max_num_sentences=1,
    )
    if not config.validate():
        raise RuntimeError(f"Kokoro model is incomplete. Remove {model} and retry.")
    return runtime.OfflineTts(config)


def kokoro_wav(engine, text):
    # Bound the float sample list returned by the binding, even for a long paragraph.
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wav:
        wav.setparams((1, 2, engine.sample_rate, 0, "NONE", "not compressed"))
        for chunk in textwrap.wrap(text, width=300, break_on_hyphens=False):
            audio = engine.generate(chunk, sid=0, speed=1.0)
            pcm = array("h", (max(-32768, min(32767, round(x * 32768))) for x in audio.samples))
            if sys.byteorder != "little":
                pcm.byteswap()
            if buf.tell() + 2 * len(pcm) + 44 > 32 * 1024 * 1024:
                raise ValueError("Kokoro audio is too long. Split the text into shorter utterances.")
            wav.writeframesraw(pcm)
        if wav.getnframes() == 0:
            raise ValueError("Kokoro found no pronounceable English words in this text")
    return buf.getvalue()


def reply(out, tag, payload=b""):
    out.write(tag + struct.pack(">I", len(payload)))
    out.write(payload)
    out.flush()


def main():
    # Reserve the original stdout for framed replies. Native engine diagnostics may
    # contain the utterance, and stdout from a native library would corrupt the frame.
    with os.fdopen(os.dup(1), "wb") as out, open(os.devnull, "wb") as quiet:
        os.dup2(quiet.fileno(), 1)
        os.dup2(quiet.fileno(), 2)
        try:
            if os.nice(0) < 15:
                os.nice(15 - os.nice(0))
            home = Path(sys.argv[1])

            def progress(done, total):
                reply(out, b"P", struct.pack(">QQ", done, total))

            if sys.argv[2] == "hear":
                convert = hearing(home, progress)
                limit = 120 * 32000
            else:
                engine = kokoro_engine(home, progress)
                def convert(data):
                    return kokoro_wav(engine, data.decode("utf-8"))
                limit = 4096
            reply(out, b"R")
            while header := sys.stdin.buffer.read(4):
                size, = struct.unpack(">I", header)
                if not 0 < size <= limit:
                    raise ValueError("Unexpected speech frame length")
                data = sys.stdin.buffer.read(size)
                if len(data) != size:
                    return
                reply(out, b"W", convert(data))
        except Exception as error:
            reply(out, b"E", str(error).encode("utf-8", "replace")[:4096])


if __name__ == "__main__":
    main()
