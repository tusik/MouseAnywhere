"""Read the application version and let Cargo sync a version bump before --locked builds."""

import json
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
metadata = subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--no-deps"], cwd=root
)
(package,) = json.loads(metadata)["packages"]
name, version = package["name"], package["version"]

# Avoid resolving dependencies again when the application version is already locked.
lock = (root / "Cargo.lock").read_text(encoding="utf-8")
if f'name = "{name}"\nversion = "{version}"\n' not in lock:
    subprocess.run(["cargo", "update", "--package", name], cwd=root, check=True, stdout=sys.stderr)

print(version)
