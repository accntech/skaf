#!/usr/bin/env python3
"""Collect the native Baya PDF workspace build's notices, including vendored code."""

from functools import lru_cache
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
SUPPLEMENTS = ROOT / "licenses"
NOTICE = re.compile(
    r"^(?:unlicen[cs]e|licen[cs]es?|copying|copyright|notices?|authors|third.party|"
    r"patents|attribution|acknowledg(?:e)?ments?|contributors)(?:$|[._-])", re.I
)

# These files are outside the corresponding crate's top-level license files.
EXTRA = {
    "aws-lc-sys": ["aws-lc/LICENSE", "aws-lc/third_party/fiat/LICENSE"],
    "craft-prc": ["../../licenses/prc-rs/LICENSE.txt"],
    "hayro-cmap": ["assets/LICENSE.txt"],
    "hayro-interpret": ["assets/LICENSE_FOXIT", "assets/CGATS_LICENSE.txt"],
    "hayro-jpeg2000": ["assets/LICENSE.txt"],
    "regex-syntax": ["src/unicode_tables/LICENSE-UNICODE"],
    "tracing-core": ["src/spin/LICENSE"],
}

# Some crates.io archives omit their repository-level license. See licenses/README.md.
UPSTREAM = {
    "https://github.com/boa-dev/boa": ["boa-MIT.txt"],
    "https://github.com/DioxusLabs/taffy": ["taffy-MIT.txt"],
    "https://github.com/madsmtm/objc2": ["objc2-MIT.txt", "objc2-LICENSE.md"],
    "https://gitlab.redox-os.org/redox-os/seahash": ["seahash-MIT.txt"],
}


def run(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def dependencies():
    # Metadata alone also resolves dev features such as GPUI's test support.
    host = run("rustc", "--print", "host-tuple")
    meta = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1",
                          "--filter-platform", host))
    tree = run("cargo", "tree", "--locked", "--workspace", "--target", host,
               "--edges", "normal,build", "--prefix", "none", "--format", "{p}")
    built = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    selected = [p for p in meta["packages"] if (p["name"], "v" + p["version"]) in built]
    matched = {(p["name"], "v" + p["version"]) for p in selected}
    if matched != built or len(selected) != len(built):
        raise ValueError("Cargo tree and metadata disagree or package versions are ambiguous")
    # Path dependencies under vendor/ are third-party, even though their source is null.
    return [p for p in selected if p["id"] not in meta["workspace_members"]]


@lru_cache(maxsize=None)
def notices_in(directory):
    return [p for p in sorted(directory.iterdir()) if NOTICE.match(p.name) and p.is_file()]


def package_files(pkg, dirs, apache):
    name = pkg["name"]
    directory = Path(pkg["manifest_path"]).parent
    paths = notices_in(directory).copy()
    if pkg["license_file"]:
        paths.append(directory / pkg["license_file"])
    if (pkg["source"] or "").startswith("git+"):
        # Shared licenses and NOTICE files in monorepos, including craft-libs.
        checkout = next(parent for parent in (directory, *directory.parents)
                        if (parent / ".git").exists())
        if checkout != directory:
            paths.extend(notices_in(checkout))

    if name == "alloc-stdlib":
        paths.append(SUPPLEMENTS / "alloc-stdlib-BSD.txt")
    elif name in ("rust-i18n-macro", "rust-i18n-support"):
        paths.append(dirs["rust-i18n"] / "LICENSE")
    elif name == "gpui-kit-assets":
        paths.append(dirs["gpui-component"] / "LICENSE-APACHE")
    elif not paths:
        paths.extend(SUPPLEMENTS / f for f in UPSTREAM.get(pkg["repository"], []))

    # A shared copy covers the Apache option for dual-licensed packages that
    # publish only an SPDX expression. Do not drop additional AND obligations.
    expression = pkg["license"] or ""
    if "Apache-2.0" in expression and " AND " not in expression:
        # Some upstream LICENSE-APACHE files contain just the short notice.
        paths.append(apache)
    if not pkg["license_file"] and not any(
        f == apache or f.parent == SUPPLEMENTS or f.name.lower().startswith(
            ("license", "licence", "unlicense", "copying")
        ) for f in paths
    ):
        raise ValueError(f"Missing license for {name} {pkg['version']} ({expression})")
    paths.extend(directory / f for f in EXTRA.get(name, []))
    if name == "jpeg-encoder":
        paths.append(dirs["craft-image-codecs"] / "NOTICE")
    return paths


def font_notices():
    for family in ("Inter", "DancingScript", "JetBrainsMono"):
        yield family, ROOT / "assets/fonts" / f"OFL-{family}.txt"
    if not os.environ.get("CRAFT_FONTS_DIR"):
        return
    checkout = (ROOT / os.environ["CRAFT_FONTS_DIR"]).resolve()
    for filename in ("manifest.txt", "simplified-chinese-manifest.txt"):
        manifest = checkout / "fonts" / filename
        if filename != "manifest.txt" and not manifest.exists():
            continue
        for line in manifest.read_text(encoding="utf-8").splitlines():
            if line.strip() and not line.lstrip().startswith("#"):
                family, style, _, _, license_id, file, *_ = map(str.strip, line.split("|"))
                path = (checkout / file).resolve()
                path.relative_to(checkout)
                yield f"{family} {style} ({license_id})", path


def collect(output):
    packages = dependencies()
    dirs = {p["name"]: Path(p["manifest_path"]).parent for p in packages}
    rust = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
    apache = rust / "licenses/Apache-2.0.txt"
    texts = {}
    index = []

    @lru_cache(maxsize=None)
    def read(path):
        return path.read_text(encoding="utf-8").strip()

    def add(label, paths):
        refs = []
        for path in paths:
            text = read(path)
            if not text:
                raise ValueError(f"Empty license or notice in {path}")
            number = texts.setdefault(text, len(texts) + 1)
            refs.append(f"[{number}]")
        index.append(f"{label}  {' '.join(dict.fromkeys(refs))}")

    add("Engine, CLI and library crates • adapted from ArtCraft Team release 0.23.1",
        [ROOT / "engine/LICENSE-MIT", ROOT / "cli/LICENSE-MIT",
         ROOT / "engine/NOTICE.md", ROOT / "cli/NOTICE.md"])
    add("Additional source code and data notices", [SUPPLEMENTS / "source-notices.txt"])
    add("Microsoft Office conversion scripts", [ROOT / "LICENSE"])
    add("Lucide and Feather icons", [ROOT / "assets/LICENSE-LUCIDE"])
    add("Catppuccin VSCode file icons", [ROOT / "assets/catppuccin/LICENSE"])
    for family, path in font_notices():
        add(f"Font • {family}", [path])
    add("Rust standard library", [rust / "licenses/MIT.txt", apache])

    index.append("\nCargo packages and declared licenses\n")
    for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
        label = f"{pkg['name']} {pkg['version']} • {pkg['license'] or 'see license file'}"
        add(label, package_files(pkg, dirs, apache))
        if "MPL-2.0" in (pkg["license"] or ""):
            if not (pkg["source"] or "").startswith("registry+https://github.com/rust-lang/crates.io-index"):
                raise ValueError(f"Supply the corresponding MPL source for {label}")
            index.append(f"    MPL source https://crates.io/api/v1/crates/{pkg['name']}/{pkg['version']}/download")

    output.mkdir(parents=True, exist_ok=True)
    with (output / "THIRD-PARTY-NOTICES.txt").open("w", encoding="utf-8") as out:
        print("Baya PDF and baya-pdf-cli — third-party licenses and notices\n", file=out)
        print("The index includes native build dependencies. Numbers refer to the full", file=out)
        print("texts below. Shared texts appear once. Upstream notices may also describe", file=out)
        print("optional components. See COPYRIGHT-library.html for Rust library credits.\n", file=out)
        print(*index, sep="\n", file=out)
        for text, number in texts.items():
            print(f"\n{'=' * 72}\n[{number}]\n\n{text}", file=out)

    for path in (ROOT / "LICENSE", ROOT / "cli/LICENSE-MIT", ROOT / "cli/NOTICE.md",
                 ROOT / "assets/LICENSE-LUCIDE", dirs["gpui"] / "LICENSE-APACHE",
                 rust / "COPYRIGHT-library.html"):
        shutil.copyfile(path, output / path.name)
    shutil.copyfile(ROOT / "engine/NOTICE.md", output / "ENGINE-NOTICE.md")
    print(f"Collected {len(texts)} license and notice texts for {len(packages)} external packages and bundled assets.")


if __name__ == "__main__":
    collect(Path(sys.argv[1]))
