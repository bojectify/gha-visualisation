#!/usr/bin/env python3
"""Audit the gpui-pre crates in Cargo.lock against the Zed source they name.

Each gpui-pre crate records the Zed crate and commit it was taken from in
`[package.metadata.gpui-pre]`. For every gpui-pre crate in Cargo.lock this
script:

  1. downloads the .crate from crates.io and checks it against Cargo.lock,
  2. fetches that Zed commit (sparse, only the crates needed),
  3. compares every source file. Patched or added files must start with a
     "Modified for gpui-pre" comment (gpui-kit's script/bump-gpui.ts adds it),
  4. compares dependencies with Zed's, after resolving `workspace = true`,
     and shows the versions we lock next to the ones Zed locks.

It prints a Markdown report for a person to read; dependency changes are
listed, not judged. Exit status: 0 if every source change is labelled,
1 if a checksum fails or a change is unlabelled, 2 on a setup error.
Crates without gpui-pre metadata (such as gpui-pre-reqwest) are listed for
a manual check. See docs/audits/ for past results.

Downloaded crates are only read, never built or run.

usage: python3 -I scripts/audit-gpui-pre.py [--workdir DIR] [--lockfile PATH]
"""

import argparse
import difflib
import hashlib
import pathlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request

REPO = pathlib.Path(__file__).resolve().parent.parent
ZED_URL = "https://github.com/zed-industries/zed.git"
MARKER = "Modified for gpui-pre"
PACKAGING_FILES = {"Cargo.toml", "Cargo.toml.orig", "Cargo.lock", ".cargo_vcs_info.json", ".cargo-ok"}
DEP_KINDS = ("dependencies", "build-dependencies")


class SetupError(Exception):
    pass


# --- downloading -------------------------------------------------------------


def gpui_pre_packages(lockfile):
    lock = tomllib.loads(lockfile.read_text())
    return sorted(
        (p for p in lock["package"] if p["name"] == "gpui-pre" or p["name"].startswith("gpui-pre-")),
        key=lambda p: p["name"],
    )


def fetch_crate(pkg, workdir):
    """Download (or reuse) the .crate, verify it, and extract it fresh."""
    name, version = pkg["name"], pkg["version"]
    archive = workdir / "downloads" / f"{name}-{version}.crate"
    archive.parent.mkdir(parents=True, exist_ok=True)

    def download():
        url = f"https://static.crates.io/crates/{name}/{name}-{version}.crate"
        req = urllib.request.Request(url, headers={"User-Agent": "crate-audit-script"})
        with urllib.request.urlopen(req) as resp:
            archive.write_bytes(resp.read())

    def matches():
        return hashlib.sha256(archive.read_bytes()).hexdigest() == pkg.get("checksum")

    if not archive.exists():
        download()
    if not matches():
        download()  # the cached copy may be stale or damaged: check a fresh one
        if not matches():
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            return None, f"checksum mismatch: Cargo.lock {pkg.get('checksum')}, crates.io {digest}"
    out = workdir / "crates"
    target = out / f"{name}-{version}"
    shutil.rmtree(target, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive) as tar:
        tar.extractall(out, filter="data")
    return target, None


# --- Zed checkout ------------------------------------------------------------


def git(*args, cwd, capture=False):
    result = subprocess.run(["git", *args], cwd=cwd, check=True, text=True, capture_output=capture)
    return result.stdout if capture else None


def checkout_zed(rev, workdir, crate_paths):
    """Sparse-checkout Zed at `rev`. `crate_paths` maps names to the dirs needed."""
    zed = workdir / "zed"
    if not (zed / ".git").exists():
        zed.mkdir(parents=True, exist_ok=True)
        git("init", "-q", cwd=zed)
        git("remote", "add", "origin", ZED_URL, cwd=zed)
    git("fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", rev, cwd=zed)
    patterns = ["/Cargo.toml", "/Cargo.lock", "/LICENSE-APACHE", *(f"/{p}/" for p in sorted(set(crate_paths)))]
    git("sparse-checkout", "set", "--no-cone", *patterns, cwd=zed)
    git("checkout", "-q", "-f", rev, cwd=zed)
    git("clean", "-fdq", cwd=zed)
    return zed


def zed_crate_paths(zed_root_manifest):
    """Map Zed crate names to their directories, from [workspace.dependencies]."""
    deps = zed_root_manifest["workspace"]["dependencies"]
    return {name: spec["path"] for name, spec in deps.items() if isinstance(spec, dict) and "path" in spec}


# --- source comparison -------------------------------------------------------


def files_under(root, skip_nested_crates):
    found = set()
    for path in root.rglob("*"):
        if not path.is_file():  # follows symlinks such as LICENSE-APACHE -> ../../LICENSE-APACHE
            continue
        rel = path.relative_to(root)
        if skip_nested_crates and any(
            (root / pathlib.Path(*rel.parts[:i]) / "Cargo.toml").exists() for i in range(1, len(rel.parts))
        ):
            continue  # belongs to a crate nested inside this one
        found.add(rel.as_posix())
    return found


def is_labelled(text):
    return any(MARKER in line for line in text.splitlines()[:5])


def compare_source(crate_dir, zed_dir, zed_root, paths):
    """Classify every file of a published crate against its Zed directory.

    Returns a dict with lists: identical, vendored, patched, added, unlabelled, omitted.
    `patched` and `added` hold (path, diff_or_text) pairs for the report.
    """
    result = {k: [] for k in ("identical", "vendored", "patched", "added", "unlabelled", "omitted")}
    crate_files = {f for f in files_under(crate_dir, False) if f not in PACKAGING_FILES}
    zed_files = files_under(zed_dir, True) - {"Cargo.toml"}

    for rel in sorted(crate_files):
        ours = (crate_dir / rel).read_bytes()
        counterpart = zed_dir / rel
        vendored = False
        parts = rel.split("/")
        if parts[0] == "vendor" and len(parts) > 2 and parts[1] in paths:
            counterpart = zed_root / paths[parts[1]] / "/".join(parts[2:])
            vendored = True
        if counterpart.is_file() and counterpart.read_bytes() == ours:
            result["vendored" if vendored else "identical"].append(rel)
            continue
        text = ours.decode("utf-8", errors="replace")
        if not is_labelled(text):
            result["unlabelled"].append(rel)
        elif counterpart.is_file():
            theirs = counterpart.read_text(errors="replace")
            diff = difflib.unified_diff(
                theirs.splitlines(keepends=True), text.splitlines(keepends=True), f"zed/{rel}", f"gpui-pre/{rel}", n=2
            )
            result["patched"].append((rel, "".join(diff)))
        else:
            result["added"].append((rel, text))

    omitted = zed_files - crate_files
    result["omitted"] = sorted({f.split("/")[0] + ("/" if "/" in f else "") for f in omitted})
    return result


# --- dependency comparison ---------------------------------------------------


def as_table(spec):
    return {"version": spec} if isinstance(spec, str) else dict(spec)


def resolve_workspace(name, spec, ws_deps):
    spec = as_table(spec)
    if not spec.pop("workspace", False):
        return spec
    base = as_table(ws_deps[name])
    features = sorted(set(base.get("features", [])) | set(spec.pop("features", [])))
    base.update(spec)
    if features:
        base["features"] = features
    return base


def dep_entries(manifest):
    """{(target, kind, name with '-' -> '_'): (name, spec)} for normal and build deps."""
    out = {}
    tables = [(None, manifest)] + list(manifest.get("target", {}).items())
    for target, table in tables:
        for kind in DEP_KINDS:
            for name, spec in table.get(kind, {}).items():
                out[(target, kind, name.replace("-", "_"))] = (name, spec)
    return out


def caret(req):
    return req.lstrip("^") if req else req


def compare_deps(zed_manifest, published_manifest, ws_deps):
    """Return (lines, package names whose version requirement changed)."""
    zed = {k: (n, resolve_workspace(n, s, ws_deps)) for k, (n, s) in dep_entries(zed_manifest).items()}
    pub = {k: (n, as_table(s)) for k, (n, s) in dep_entries(published_manifest).items()}
    lines, changed_versions = [], set()

    for key in sorted(zed.keys() | pub.keys(), key=str):
        target, kind, _ = key
        where = f" ({kind}, `{target}`)" if target else f" ({kind})" if kind != "dependencies" else ""
        if key not in pub:
            name, spec = zed[key]
            lines.append(f"- removed `{name}`{where}")
            continue
        if key not in zed:
            name, spec = pub[key]
            lines.append(f"- added `{name}` {spec.get('version', '')}{where}")
            continue
        name, z = zed[key]
        _, p = pub[key]
        package = p.get("package", name)
        notes = []
        if "path" in z:  # in-tree Zed crate: should now be another gpui-pre crate
            if not package.startswith("gpui-pre"):
                notes.append(f"in-tree crate now comes from `{package}` {p.get('version')}")
        elif "git" in z:
            notes.append(f"git `{z['git']}` @ `{z.get('rev', z.get('branch', '?'))[:7]}` → crates.io `{package}` {p.get('version')}")
            changed_versions.add(package)
        elif caret(z.get("version")) != caret(p.get("version")):
            notes.append(f"version `{z.get('version')}` → `{p.get('version')}`")
            changed_versions.add(package)
        for flag, default in (("optional", False), ("default-features", True)):
            if z.get(flag, default) != p.get(flag, default):
                notes.append(f"{flag} {z.get(flag, default)} → {p.get(flag, default)}")
        zf, pf = set(z.get("features", [])), set(p.get("features", []))
        if zf != pf:
            notes.append(f"features -{sorted(zf - pf)} +{sorted(pf - zf)}")
        if notes:
            lines.append(f"- `{name}`{where}: " + "; ".join(notes))

    zfeat, pfeat = zed_manifest.get("features", {}), published_manifest.get("features", {})
    for feature in sorted(zfeat.keys() | pfeat.keys()):
        if sorted(zfeat.get(feature, [])) != sorted(pfeat.get(feature, [])):
            lines.append(f"- feature `{feature}`: {zfeat.get(feature)} → {pfeat.get(feature)}")
    return lines, changed_versions


def locked_versions(lockfile, names):
    lock = tomllib.loads(lockfile.read_text())
    out = {}
    for pkg in lock["package"]:
        if pkg["name"] in names:
            source = pkg.get("source", "")
            git_rev = f" (git {source.rsplit('#', 1)[-1][:7]})" if source.startswith("git+") else ""
            out.setdefault(pkg["name"], []).append(pkg["version"] + git_rev)
    return out


# --- report ------------------------------------------------------------------


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--workdir", type=pathlib.Path, help="keep downloads and the Zed checkout here (reused on later runs)")
    parser.add_argument("--lockfile", type=pathlib.Path, default=REPO / "Cargo.lock")
    args = parser.parse_args()

    workdir = args.workdir or pathlib.Path(tempfile.mkdtemp(prefix="audit-gpui-pre-"))
    workdir.mkdir(parents=True, exist_ok=True)
    try:
        return run(args.lockfile.resolve(), workdir.resolve())
    except (SetupError, subprocess.CalledProcessError, OSError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    finally:
        if not args.workdir:
            shutil.rmtree(workdir, ignore_errors=True)


def run(lockfile, workdir):
    packages = gpui_pre_packages(lockfile)
    if not packages:
        raise SetupError(f"no gpui-pre crates in {lockfile}")

    failures, manual, crates = [], [], []
    for pkg in packages:
        crate_dir, problem = fetch_crate(pkg, workdir)
        label = f"{pkg['name']} {pkg['version']}"
        if problem:
            failures.append(f"`{label}`: {problem}")
            continue
        manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text())
        meta = manifest.get("package", {}).get("metadata", {}).get("gpui-pre")
        if not meta:
            manual.append(f"`{label}`: {manifest['package'].get('description', '(no description)')}")
            continue
        crates.append((label, crate_dir, manifest, meta["zed-crate"], meta["zed-rev"]))

    revs = {rev for *_, rev in crates}
    if len(revs) != 1:
        raise SetupError(f"expected one Zed commit across gpui-pre crates, found {sorted(revs)}")
    rev = revs.pop()

    zed = checkout_zed(rev, workdir, [])  # fetch first so the root manifest can be read
    zed_root_manifest = tomllib.loads(git("show", f"{rev}:Cargo.toml", cwd=zed, capture=True))
    paths = zed_crate_paths(zed_root_manifest)
    needed = []
    for label, crate_dir, _, zed_crate, _ in crates:
        if zed_crate not in paths:
            raise SetupError(f"{label}: Zed crate `{zed_crate}` not found in Zed's [workspace.dependencies]")
        needed.append(paths[zed_crate])
        vendor = crate_dir / "vendor"
        if vendor.is_dir():
            needed += [paths[d.name] for d in vendor.iterdir() if d.name in paths]
    zed = checkout_zed(rev, workdir, needed)
    ws_deps = zed_root_manifest["workspace"]["dependencies"]

    subject = git("log", "-1", "--format=%cs %s", rev, cwd=zed, capture=True).strip()
    print(f"# gpui-pre audit against zed@{rev[:7]}\n")
    print(f"Zed commit `{rev}` ({subject}). Lockfile: `{lockfile}`.\n")

    identical_crates, changed_versions = [], set()
    sections = []
    for label, crate_dir, manifest, zed_crate, _ in crates:
        zed_dir = zed / paths[zed_crate]
        src = compare_source(crate_dir, zed_dir, zed, paths)
        deps, versions = compare_deps(tomllib.loads((zed_dir / "Cargo.toml").read_text()), manifest, ws_deps)
        changed_versions |= versions
        failures += [f"`{label}`: unlabelled change in `{f}`" for f in src["unlabelled"]]
        if not (src["patched"] or src["added"] or src["unlabelled"] or src["vendored"] or deps):
            identical_crates.append(label)
        out = [f"### `{label}` ← `{paths[zed_crate]}`\n"]
        summary = f"{len(src['identical'])} files identical"
        if src["vendored"]:
            summary += f", {len(src['vendored'])} vendored copies identical to Zed ({', '.join(src['vendored'])})"
        if src["omitted"]:
            summary += f"; not shipped: {', '.join(src['omitted'])}"
        out.append(summary + ".\n")
        for rel in src["unlabelled"]:
            out.append(f"**UNLABELLED CHANGE: `{rel}`.** Read it in the workdir before trusting this crate.\n")
        for rel, diff in src["patched"]:
            out.append(f"Patched `{rel}`:\n\n```diff\n{diff}```\n")
        for rel, text in src["added"]:
            out.append(f"Added `{rel}`:\n\n```rust\n{text}```\n")
        if deps:
            out.append("Dependencies:\n\n" + "\n".join(deps) + "\n")
        if len(out) > 2 or src["vendored"]:
            sections.append("\n".join(out))

    if identical_crates:
        print("## Identical to Zed (source and dependencies)\n")
        print(", ".join(f"`{c}`" for c in identical_crates) + "\n")
    print("## Differences\n")
    print("\n".join(sections) if sections else "None.\n")

    if changed_versions:
        ours = locked_versions(lockfile, changed_versions)
        theirs = locked_versions(zed / "Cargo.lock", changed_versions)
        print("## Locked versions where the requirement differs from Zed\n")
        print("| Crate | Zed locks | We lock |\n|---|---|---|")
        for name in sorted(changed_versions):
            print(f"| `{name}` | {', '.join(theirs.get(name, ['—']))} | {', '.join(ours.get(name, ['not locked']))} |")
        print()

    if manual:
        print("## Check by hand (no gpui-pre metadata)\n")
        print("\n".join(f"- {m}" for m in manual) + "\n")
    print("## Result\n")
    if failures:
        print("**FAILED**\n\n" + "\n".join(f"- {f}" for f in failures))
        return 1
    print(f"Pass: all source changes in {len(crates)} crates are labelled `{MARKER}`. Read the differences above.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
