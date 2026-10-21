#!/usr/bin/env python3
"""Run the probe against an already built Rig 0.45.0 from this workspace."""

import argparse
from pathlib import Path
import subprocess
import tempfile


def main() -> None:
    source = Path(__file__).resolve().parent
    root = source.parents[2]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--deps", type=Path, default=root / "target/debug/deps")
    args = parser.parse_args()
    deps = args.deps.resolve()
    candidates = []
    for library in deps.glob("librig_core-*.rlib"):
        stamp = library.stem.removeprefix("librig_core-")
        inputs = deps / f"rig_core-{stamp}.d"
        if inputs.is_file() and "/rig-core-0.45.0/" in inputs.read_text():
            candidates.append(library)
    if not candidates:
        parser.error("Build dolores-core with Rig 0.45.0 first, or pass its --deps directory.")
    library = max(candidates, key=lambda candidate: candidate.stat().st_mtime)
    with tempfile.TemporaryDirectory(prefix="dolores-rig-045-") as directory:
        executable = Path(directory) / "probe"
        subprocess.run(
            [
                "rustc", "--edition=2024", str(source / "probe.rs"),
                "--extern", f"rig_core={library}",
                "-L", f"dependency={deps}", "-o", str(executable),
            ],
            check=True,
        )
        subprocess.run([str(executable)], check=True)


if __name__ == "__main__":
    main()
