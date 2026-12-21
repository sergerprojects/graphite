"""Build one signed data update. Never uploads, stages or commits anything."""
import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parent.parent
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("source", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("--key", type=Path, default=Path.home() / ".graphite/updater.key")
args = parser.parse_args()
payload = args.source.read_bytes()
document = json.loads(payload)
if document.get("schema") != "graphite-content-v1" or not 0 < document["revision"] < 2**53:
    parser.error("Expected a version 1 content file with a positive revision")
if args.output.exists() or args.output.is_symlink():
    parser.error("Choose a new output file")
with tempfile.TemporaryDirectory() as tmp:
    data = Path(tmp) / "content.json"
    data.write_bytes(payload)
    env = os.environ.copy()
    env.pop("TAURI_SIGNING_PRIVATE_KEY", None)
    env.setdefault("TAURI_SIGNING_PRIVATE_KEY_PASSWORD", "")
    subprocess.run([root / "frontend/node_modules/.bin/tauri", "signer", "sign",
                    "-f", args.key.resolve(), data], env=env, check=True, stdout=subprocess.DEVNULL)
    signed = json.dumps({"payload": base64.b64encode(payload).decode(),
                         "signature": data.with_suffix(".json.sig").read_text().strip()})
    if len(signed) > 512 * 1024:
        parser.error("Signed content exceeds 512 KiB")
    with args.output.open("x") as out:
        out.write(signed)
