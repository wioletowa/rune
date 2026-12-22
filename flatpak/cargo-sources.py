#!/usr/bin/env python3
"""Write cargo-sources.json from Cargo.lock. Run after changing dependencies."""
import json
import tomllib
from pathlib import Path

here = Path(__file__).parent
lock = tomllib.loads((here.parent / "Cargo.lock").read_text())
sources = []
for p in lock["package"]:
    if "source" not in p:
        continue
    if not p["source"].startswith("registry+"):
        raise SystemExit(f"Unsupported source: {p['source']}")
    name, version, checksum = p["name"], p["version"], p["checksum"]
    dest = f"cargo/vendor/{name}-{version}"
    sources += [
        {
            "type": "archive",
            "archive-type": "tar-gzip",
            "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
            "sha256": checksum,
            "dest": dest,
        },
        {
            "type": "inline",
            "contents": json.dumps({"package": checksum, "files": {}}),
            "dest": dest,
            "dest-filename": ".cargo-checksum.json",
        },
    ]
sources.append(
    {
        "type": "inline",
        "contents": '[source.crates-io]\nreplace-with = "vendored"\n\n'
        '[source.vendored]\ndirectory = "/run/build/rune/cargo/vendor"\n',
        "dest": "cargo",
        "dest-filename": "config.toml",
    }
)
(here / "cargo-sources.json").write_text(json.dumps(sources, indent=1) + "\n")
