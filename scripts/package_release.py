"""Build a public release archive and verify that the extracted server starts."""

import argparse
import json
from pathlib import Path
import shutil
import socket
import subprocess
import tarfile
from tempfile import TemporaryDirectory
import time
from urllib.request import ProxyHandler, build_opener
from zipfile import ZIP_DEFLATED, ZipFile


ROOT = Path(__file__).resolve().parents[1]
TARGETS = {
    "x86_64-unknown-linux-musl": ("linux-x86_64-musl", "xishu", ".tar.gz"),
    "x86_64-pc-windows-msvc": ("windows-x86_64", "xishu.exe", ".zip"),
}
# Ship public files individually: a developer checkout can also have a live config,
# private quotes and an independently built website next to these files.
PUBLIC_FILES = ("config.example.json", "data/places.jsonc", "data/quotes.example.jsonc", "README.md", "LICENSE")


def check_health(executable, version):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    package = executable.parent
    config = json.loads((package / "config.example.json").read_text(encoding="utf-8"))
    config["listen"] = f"127.0.0.1:{port}"
    (package / "config.json").write_text(json.dumps(config), encoding="utf-8")

    # Run from outside the package: data must resolve relative to the executable.
    http = build_opener(ProxyHandler({}))
    process = subprocess.Popen([str(executable)], cwd=package.parent)
    try:
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError(f"Extracted server exited with status {process.returncode}")
            try:
                with http.open(f"http://127.0.0.1:{port}/v1/health", timeout=1) as response:
                    health = json.load(response)
            except OSError:
                time.sleep(0.2)
                continue
            if health["name_en"] != "CyreneAPI" or health["version"] != version:
                raise RuntimeError(f"Unexpected /v1/health response for v{version}: {health}")
            return
        raise RuntimeError("Extracted server did not return /v1/health within 30 seconds")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("version", help="Version read from the Cargo manifest")
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path, help="Override the Cargo binary path")
    args = parser.parse_args()

    platform, exe_name, suffix = TARGETS[args.target]
    binary = args.binary or ROOT / "target" / args.target / "release" / exe_name
    stem = f"xishu-v{args.version}-{platform}"
    files = [(ROOT / name, name) for name in PUBLIC_FILES]
    files.append((binary, exe_name))
    if suffix == ".tar.gz":
        files.append((ROOT / "scripts/xishu.service", "scripts/xishu.service"))

    with TemporaryDirectory() as work:
        archive = Path(work) / (stem + suffix)
        extracted = Path(work) / "unpacked"
        if suffix == ".tar.gz":
            with tarfile.open(archive, "w:gz") as output:
                for source, name in files:
                    output.add(source, arcname=f"{stem}/{name}", recursive=False)
            with tarfile.open(archive, "r:gz") as output:
                output.extractall(extracted, filter="data")
        else:
            with ZipFile(archive, "w", compression=ZIP_DEFLATED) as output:
                for source, name in files:
                    output.write(source, arcname=f"{stem}/{name}")
            with ZipFile(archive) as output:
                output.extractall(extracted)
        check_health(extracted / stem / exe_name, args.version)
        args.output.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(archive, args.output / archive.name)
        print(f"Verified {archive.name}")


if __name__ == "__main__":
    main()
