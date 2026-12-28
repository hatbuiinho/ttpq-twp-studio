#!/usr/bin/env python3
"""Build the Studio app bundle and ZIP for Sparkle on macOS."""

import argparse
import base64
import json
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile
from urllib.parse import urlsplit


def run(*command):
    subprocess.run(command, check=True)


def install_dock_icon(resources, staging):
    source = Path(__file__).resolve().parent / "assets" / "ttpq-studio-dock-icon.png"
    iconset = staging / "TTPQStudio.iconset"
    iconset.mkdir()
    # Keep Finder's bundle icon and eframe's runtime icon on the same artwork.
    for points in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            pixels = str(points * scale)
            target = iconset / f"icon_{points}x{points}{suffix}.png"
            subprocess.run(
                ["sips", "-z", pixels, pixels, source, "--out", target],
                stdout=subprocess.DEVNULL,
                check=True,
            )
    run("iconutil", "-c", "icns", iconset, "-o", resources / "TTPQStudio.icns")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--resources", type=Path, required=True)
    parser.add_argument("--sparkle", type=Path, required=True, help="Extracted Sparkle release directory")
    parser.add_argument("--public-key", required=True)
    parser.add_argument("--feed-url", required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--build", type=int, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--trial", action="store_true", help="Use an isolated bundle ID for a localhost trial")
    parser.add_argument("--include-bundled-skills", action="store_true", help="Include local project skill assets in a private package")
    args = parser.parse_args()

    if len(base64.b64decode(args.public_key, validate=True)) != 32:
        parser.error("Expected a 32-byte EdDSA public key encoded in Base64")
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.version) or args.build <= 0:
        parser.error("Expected a numeric X.Y.Z version and positive build number")

    url = urlsplit(args.feed_url)
    local_trial = args.trial and url.scheme == "http" and url.hostname == "localhost"
    if not (local_trial or (url.scheme == "https" and url.hostname)):
        parser.error("Use an HTTPS feed or a localhost HTTP feed with --trial")

    name = "TTPQ Studio" if not args.trial else "TTPQ Studio Updater Trial"
    executable = "ttpq-studio-spike"
    metadata = {
        "CFBundleName": name,
        "CFBundleDisplayName": name,
        "CFBundleIdentifier": "local.ttpq.studio.updatertrial" if args.trial else "local.ttpq.studio",
        "CFBundleExecutable": executable,
        "CFBundleIconFile": "TTPQStudio.icns",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": args.version,
        "CFBundleVersion": str(args.build),
        "NSHighResolutionCapable": True,
        "SUFeedURL": args.feed_url,
        "SUPublicEDKey": args.public_key,
        "SUEnableAutomaticChecks": False,
        "SUAllowsAutomaticUpdates": False,
        "SUVerifyUpdateBeforeExtraction": True,
        "SURequireSignedFeed": True,
        "SURequireFeedBundleIdentifier": True,
        "SUSignedFeedFailureExpirationInterval": 0,
    }
    document_types = json.loads((Path(__file__).parent / "assets" / "document-types.json").read_text())
    metadata["CFBundleDocumentTypes"] = [
        {"CFBundleTypeName": entry["name"],
         "CFBundleTypeRole": "Viewer" if entry["kind"] == "Pdf" else "Editor",
         "LSHandlerRank": "Alternate",
         "LSItemContentTypes": [entry["uti"]]}
        for entry in document_types
    ]
    metadata["UTImportedTypeDeclarations"] = [
        {"UTTypeIdentifier": entry["uti"], "UTTypeDescription": entry["name"],
         "UTTypeConformsTo": [entry["imported"]],
         "UTTypeTagSpecification": {"public.filename-extension": entry["extensions"]}}
        for entry in document_types if "imported" in entry
    ]
    if local_trial:
        metadata["NSAppTransportSecurity"] = {"NSAllowsLocalNetworking": True}

    args.output.mkdir(parents=True, exist_ok=True)
    filename = f'{name.replace(" ", "-")}-{args.version}-macOS-arm64.zip'
    destination = args.output.resolve() / filename
    if destination.exists():
        parser.error(f"Output already exists: {destination}")
    with tempfile.TemporaryDirectory(dir=args.output) as directory:
        app = Path(directory) / f"{name}.app"
        contents = app / "Contents"
        frameworks = contents / "Frameworks"
        frameworks.mkdir(parents=True)
        (contents / "MacOS").mkdir()
        binary = contents / "MacOS" / executable
        run("ditto", args.binary, binary)
        run("strip", "-S", binary)
        resources = contents / "Resources"
        resources.mkdir()
        names = ["ASSETS.md", "LICENSE-APACHE", "LICENSE-MIT", "NOTICE", "licenses"]
        if args.include_bundled_skills:
            names.append("skills")
        for name in names:
            run("ditto", args.resources / name, resources / name)
        install_dock_icon(resources, Path(directory))
        run("ditto", args.sparkle / "Sparkle.framework", frameworks / "Sparkle.framework")
        run("ditto", args.sparkle / "LICENSE", contents / "Resources" / "Sparkle-LICENSE")
        (contents / "Info.plist").write_bytes(plistlib.dumps(metadata))
        run("codesign", "--force", "--sign", "-", app)
        run("codesign", "--verify", "--deep", "--strict", app)
        archive = Path(directory) / filename
        run("ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, archive)
        archive.rename(destination)
    print(destination)


if __name__ == "__main__":
    main()
