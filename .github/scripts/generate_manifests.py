#!/usr/bin/env python3
"""Generate Homebrew, Scoop, and Winget manifests from a release's SHA256SUMS (DIST-03).

Usage:
    python3 .github/scripts/generate_manifests.py \
        --version 0.9.16 \
        --sums SHA256SUMS \
        --out dist/manifests
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

REPO = "k-wrk/Orbita"


def parse_sums(path: Path) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        parts = line.strip().split()
        if len(parts) >= 2:
            digest = parts[0].lower()
            name = parts[1].lstrip("*")
            sums[name] = digest
    return sums


def url(version: str, asset: str) -> str:
    return f"https://github.com/{REPO}/releases/download/v{version}/{asset}"


def render_homebrew(version: str, sums: dict[str, str]) -> str:
    mac_arm = sums["ob-macos-arm64.tar.gz"]
    mac_x64 = sums["ob-macos-x64.tar.gz"]
    lin_arm = sums["ob-linux-arm64.tar.gz"]
    lin_x64 = sums["ob-linux-x64.tar.gz"]
    return f'''class Orbita < Formula
  desc "Fast, secure, all-in-one runtime, package manager, and compiler for Lua/TypeLua"
  homepage "https://k-wrk.github.io/Orbita/"
  version "{version}"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "{url(version, "ob-macos-arm64.tar.gz")}"
      sha256 "{mac_arm}"
    else
      url "{url(version, "ob-macos-x64.tar.gz")}"
      sha256 "{mac_x64}"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "{url(version, "ob-linux-arm64.tar.gz")}"
      sha256 "{lin_arm}"
    else
      url "{url(version, "ob-linux-x64.tar.gz")}"
      sha256 "{lin_x64}"
    end
  end

  def install
    bin.install "ob"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/ob --version")
  end
end
'''


def render_scoop(version: str, sums: dict[str, str]) -> str:
    manifest = {
        "version": version,
        "description": "Fast, secure, all-in-one runtime, package manager, and compiler for Lua/TypeLua",
        "homepage": "https://k-wrk.github.io/Orbita/",
        "license": "Apache-2.0",
        "architecture": {
            "64bit": {
                "url": url(version, "ob-windows-x64.zip"),
                "hash": sums["ob-windows-x64.zip"],
            },
            "arm64": {
                "url": url(version, "ob-windows-arm64.zip"),
                "hash": sums["ob-windows-arm64.zip"],
            },
        },
        "bin": "ob.exe",
        "checkver": {"github": f"https://github.com/{REPO}"},
        "autoupdate": {
            "architecture": {
                "64bit": {"url": f"https://github.com/{REPO}/releases/download/v$version/ob-windows-x64.zip"},
                "arm64": {"url": f"https://github.com/{REPO}/releases/download/v$version/ob-windows-arm64.zip"},
            }
        },
    }
    return json.dumps(manifest, indent=2) + "\n"


def render_winget(version: str, sums: dict[str, str]) -> str:
    win_x64 = sums["ob-windows-x64.zip"].upper()
    win_arm = sums["ob-windows-arm64.zip"].upper()
    return f"""PackageIdentifier: k-wrk.Orbita
PackageVersion: {version}
PackageLocale: en-US
Publisher: k-wrk
PackageName: Orbita
License: Apache-2.0
ShortDescription: Fast, secure, all-in-one runtime, package manager, and compiler for Lua/TypeLua
PackageUrl: https://k-wrk.github.io/Orbita/
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: ob.exe
    PortableCommandAlias: ob
Installers:
  - Architecture: x64
    InstallerUrl: {url(version, "ob-windows-x64.zip")}
    InstallerSha256: {win_x64}
  - Architecture: arm64
    InstallerUrl: {url(version, "ob-windows-arm64.zip")}
    InstallerSha256: {win_arm}
ManifestType: singleton
ManifestVersion: 1.6.0
"""


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate Homebrew, Scoop, and Winget manifests.")
    parser.add_argument("--version", required=True, help="Release version without leading v (e.g. 0.9.16)")
    parser.add_argument("--sums", required=True, type=Path, help="Path to SHA256SUMS")
    parser.add_argument("--out", required=True, type=Path, help="Output directory")
    args = parser.parse_args()

    sums = parse_sums(args.sums)
    version = args.version.lstrip("v")

    for sub, filename, content in [
        ("homebrew", "orbita.rb", render_homebrew(version, sums)),
        ("scoop", "orbita.json", render_scoop(version, sums)),
        ("winget", "k-wrk.Orbita.yaml", render_winget(version, sums)),
    ]:
        dest = args.out / sub
        dest.mkdir(parents=True, exist_ok=True)
        (dest / filename).write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
