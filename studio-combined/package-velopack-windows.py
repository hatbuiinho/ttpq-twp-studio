#!/usr/bin/env python3
"""Create a Windows x64 installer and update feed using Velopack."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--resources", type=Path, required=True, help="Studio licenses and bundled assets")
    parser.add_argument("--version", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--vpk", default="vpk")
    parser.add_argument("--trial", action="store_true")
    parser.add_argument("--include-bundled-skills", action="store_true", help="Include local project skill assets in a private package")
    args = parser.parse_args()

    package_id = "TTPQStudioUpdaterTrial" if args.trial else "TTPQStudio"
    title = "TTPQ Studio Updater Trial" if args.trial else "TTPQ Studio"
    executable = "ttpq-studio-spike.exe"
    icon = Path(__file__).resolve().parent / "assets" / "ttpq-studio-logo.ico"
    args.output.mkdir(parents=True, exist_ok=True)
    if any(args.output.iterdir()):
        parser.error("Use an empty release directory")

    with tempfile.TemporaryDirectory() as directory:
        payload = Path(directory)
        shutil.copyfile(args.binary, payload / executable)
        resources = payload / "Resources"
        resources.mkdir()
        names = ["ASSETS.md", "LICENSE-APACHE", "LICENSE-MIT", "NOTICE", "licenses"]
        if args.include_bundled_skills:
            names.append("skills")
        for name in names:
            resource = args.resources / name
            if resource.is_dir():
                shutil.copytree(resource, resources / name)
            else:
                shutil.copyfile(resource, resources / name)
        command = [args.vpk]
        if os.name != "nt":
            command.append("[win]")
        subprocess.run([
            *command, "pack", "--packId", package_id, "--packTitle", title,
            "--packVersion", args.version, "--packDir", payload, "--mainExe", executable,
            "--icon", icon,
            "--runtime", "win-x64", "--channel", "win-x64", "--delta", "None",
            "--outputDir", args.output,
        ], check=True)

    feed = args.output / "releases.win-x64.json"
    assets = json.loads(feed.read_text(encoding="utf-8-sig"))["Assets"]
    release, = [asset for asset in assets if asset["Type"] == "Full" and asset["Version"] == args.version]
    with (args.output / release["FileName"]).open("rb") as package:
        checksum = hashlib.file_digest(package, "sha256").hexdigest()
    if checksum != release["SHA256"].lower():
        raise RuntimeError(f"Invalid SHA-256 in {feed}")
    print(feed)


if __name__ == "__main__":
    main()
