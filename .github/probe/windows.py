"""Only run on a disposable Windows Actions VM. No publication or release credentials."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import hashlib
import json
import os
import shutil
import subprocess as sp
import sys
import tempfile
import threading
import time

if os.name != "nt" or os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("GRAPHITE_RUNNER_KIND") != "github-hosted":
    raise SystemExit("Disposable GitHub Windows runner required")

root = Path.cwd()
scripts = root / ".github/probe"
dist = root / "dist/Graphite-windows-x64-setup.exe"
release = root / "target/release"
scratch = Path(tempfile.mkdtemp(dir=os.environ["RUNNER_TEMP"]))
install = Path(os.environ["LOCALAPPDATA"]) / "Graphite"
exe = install / "graphite.exe"
ffmpeg = install / "ffmpeg.exe"
assert not install.exists(), "Unexpected prior installation"

def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()

def run(*args, **kw):
    return sp.run(args, check=True, **kw)

def processes():
    result = run("tasklist", "/FI", "IMAGENAME eq graphite.exe", "/FO", "CSV", "/NH", stdout=sp.PIPE)
    return b'"graphite.exe"' in result.stdout.lower()

assert not processes()
print("NSIS SHA256", digest(dist))
run(dist, "/S", "/UPDATE", timeout=120)
assert exe.is_file() and ffmpeg.is_file() and not processes(), "Initial install or quiet launch failed"
original = digest(exe)
ffmpeg_hash = digest(ffmpeg)
print("Installed production executable SHA256", original)
expected = (Path(os.environ["RUNNER_TEMP"]) / "graphite.sha").read_text().strip().lower()
print("NSIS input SHA256", expected)
assert original == expected, "Installer does not contain this build"

# Keep original installer immutable. Rebuild only the probe executable.
source = scratch / "candidate"
source.mkdir()
run("git", "archive", "--format=tar", f"--output={scratch / 'source.tar'}", "HEAD")
run("tar", "-xf", scratch / "source.tar", "-C", source)
for rel in ("frontend/out", "frontend/src-tauri/binaries"):
    shutil.copytree(root / rel, source / rel, dirs_exist_ok=True)
run(sys.executable, scripts / "wire.py", source)
run("cargo", "build", "--release", "--features", "tauri/custom-protocol", "--bin", "meetily", cwd=source / "frontend/src-tauri",
    env=dict(os.environ, CARGO_TARGET_DIR=str(root / "target")), timeout=1450)
shutil.copy2(release / "meetily.exe", exe)
instrumented = digest(exe)
assert instrumented != original

# The disposable signing key stays outside the web root and the artifact.
serve = scratch / "web"
serve.mkdir()
package = serve / dist.name
shutil.copy2(dist, package)
key = scratch / "updater"
cli = root / "frontend/node_modules/@tauri-apps/cli/tauri.js"
run("node", cli, "signer", "generate", "--ci", "-p", "", "-w", key, stdout=sp.DEVNULL)
run("node", cli, "signer", "sign", "-f", key, "-p", "", package, stdout=sp.DEVNULL)
signature = Path(str(package)+".sig").read_text().strip()
server = ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=str(serve)))
port = server.server_port
(scratch / "port.txt").write_text(str(port))
(serve / "latest.json").write_text(json.dumps({"version": "9.9.99", "platforms": {
    "windows-x86_64": {"signature": signature, "url": f"http://127.0.0.1:{port}/{dist.name}"}}}))
threading.Thread(target=server.serve_forever, daemon=True).start()
proof = scratch / "proof.log"
probe = sp.Popen([exe], cwd=install, env=dict(os.environ, GRAPHITE_PROBE_DIR=str(scratch), GRAPHITE_PROBE_HOLD="1"))
try:
    deadline = time.monotonic()+60
    while not proof.exists() or "blocked-recording" not in proof.read_text().splitlines():
        if time.monotonic()>deadline or probe.poll() is not None:
            raise RuntimeError("Capture never started")
        time.sleep(.2)
    busy = sp.run([dist, "/S"], timeout=55)
    assert busy.returncode != 0 and probe.poll() is None and digest(exe)==instrumented, "Busy install did not safely refuse"
    print("Busy installer refused", busy.returncode, "capture still running")
    (scratch / "continue.txt").touch()
    assert probe.wait(timeout=120)==0
    deadline = time.monotonic()+120
    while time.monotonic()<deadline:
        try:
            if digest(exe)==original and ffmpeg.is_file() and digest(ffmpeg)==ffmpeg_hash:
                break
        except OSError:
            pass
        time.sleep(.5)
    else:
        raise RuntimeError("Production binaries were not restored by the installer")
    time.sleep(8)
    assert not processes(), "Graphite unexpectedly restarted"
    run(sys.executable, scripts / "verify_probe.py", scratch, ffmpeg, timeout=30)
    assert digest(exe)==original and digest(package)==digest(dist)
    print("Verified quiet update, unchanged NSIS, production binary restored, no relaunch")
finally:
    server.shutdown()
    if proof.exists():
        print(proof.read_text())
