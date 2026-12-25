#!/usr/bin/env python3
"""Run the workspace's tests, or one share of them, with the test programs side by side.

usage: scripts/run_tests.py [SHARE/SHARES | --rays]

`cargo test` runs its test programs one after another, and most keep only a
few threads busy. Here Cargo builds them and hands each over with its folder,
environment and arguments (`target.*.runner`), and several run at once: one for
every four threads, at least two. TESTS_AT_ONCE overrides that.

CI runs shares on separate machines. Every test target is in exactly one share:
they are read from Cargo, so a new one needs nothing here. SECONDS only balances
the shares and starts the longest programs first.

A test that the adapter keeps from checking all it is for passes, so the end
names those tests and the adapter (`tests/support/not_run.rs` in render-wgpu).
With --rays only the test programs of render-wgpu that ask for rays run, and
such a test fails if the adapter traces none.
"""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor, as_completed
import ctypes
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

THREADS = 4
WORKERS_NICE = 10
# A program that hangs is stopped after this many seconds: the longest take twenty minutes.
LIMIT = 1800
# Then the log says where its threads are, this many calls deep.
FRAMES = 40
GDB_LIMIT = 120
LIBC = ctypes.CDLL(None) if sys.platform == "linux" else None
# The library and binary tests of every crate stay together, with the
# documentation tests and the examples' build: Cargo selects those by kind.
UNITS = "--lib --bins"
DEFAULT_SECONDS = 4
# What the longest take on a GitHub runner, two at once.
SECONDS = {
    UNITS: 740,  # with what only they compile
    "particles_land": 700,
    "voxel_volumes": 314,
    "ocean": 283,
    "indirect_light": 240,
    "garments": 213,
    "scatter": 178,
    "sun_squares": 128,
    "ocean_submerged": 123,
    "shadow_casters": 107,
    "scene": 101,
    "heightfield_shadows": 83,
    "stills": 77,
    "effects": 73,
    "motion": 66,
    "product_shaders": 59,
    "splats": 54,
    "gpu_skinning": 45,
    "heightfield_pages": 39,
    "scatter_limit": 39,
    "voxel_pictures": 39,
    "scenes": 38,
    "decals": 37,
    "water": 33,
    "parts_rigs": 32,
    "animated": 29,
    "scene_changes": 29,
    "backdrop": 27,
    "snow": 26,
    "glb_materials": 23,
    "carved_volume": 20,
    "far_texture_space": 20,
    # Among the units, so these only start early.
    "render_wgpu": 182,
    "csharp_product_core": 92,
    "csharp_engine_services": 51,
    "svc_collision": 28,
}
CARGO_TEST = ["cargo", "test", "--locked"]


def shares(targets: set[str], count: int) -> list[list[str]]:
    """The longest target first, each to the share with the least so far."""
    total = [0] * count
    share: list[list[str]] = [[] for _ in range(count)]
    for target in sorted(targets, key=lambda name: (-SECONDS.get(name, DEFAULT_SECONDS), name)):
        least = total.index(min(total))
        total[least] += SECONDS.get(target, DEFAULT_SECONDS)
        share[least].append(target)
    return share


def workspace_targets() -> set[str]:
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--no-deps"]))
    # `--test NAME` runs that name in every crate that has it, so names are
    # what is shared out.
    return {UNITS} | {
        target["name"]
        for package in metadata["packages"]
        for target in package["targets"]
        if target["kind"] == ["test"] and target["test"]
    }


def ray_selection() -> list[str]:
    """Render-wgpu's library, and its test programs that ask for a device with ray queries."""
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--no-deps"]))
    [package] = [package for package in metadata["packages"] if package["name"] == "render-wgpu"]
    return ["--package", "render-wgpu", "--lib"] + [
        word
        for target in package["targets"]
        if target["kind"] == ["test"]
        and re.search(r"\bray_gpu\(|\bheadless_with_ray_queries\(", Path(target["src_path"]).read_text())
        for word in ("--test", target["name"])
    ]


def note(directory: str, argv: list[str]) -> None:
    """As Cargo's runner: write down the program instead of running it."""
    handle, _ = tempfile.mkstemp(dir=directory)
    with os.fdopen(handle, "w") as file:
        json.dump({"argv": argv, "cwd": os.getcwd(), "env": dict(os.environ)}, file)


def programs(selection: list[str]) -> list[dict]:
    if subprocess.run([*CARGO_TEST, "--no-run", *selection]).returncode:
        sys.exit("the tests do not build")
    with tempfile.TemporaryDirectory(prefix="rusty-engine-tests.") as directory:
        runner = json.dumps([sys.executable, str(Path(__file__).resolve()), "--note", directory])
        listed = subprocess.run(
            [*CARGO_TEST, "--color", "never", "--config", f"target.'cfg(all())'.runner={runner}", *selection],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        found = [json.loads(path.read_text()) for path in Path(directory).iterdir()]
    # Cargo names each program it starts, so none can go missing here.
    if listed.returncode or len(found) != len(re.findall(r"^\s+Running ", listed.stdout, re.M)) or not found:
        sys.exit(f"{listed.stdout}\nCargo handed over {len(found)} test programs")
    for program in found:
        program["name"] = re.sub(r"-[0-9a-f]{16}(\.exe)?$", "", Path(program["argv"][0]).name)
    return sorted(found, key=lambda p: (-SECONDS.get(p["name"], DEFAULT_SECONDS), p["name"]))


def let_gdb_attach() -> None:
    """In a program about to start: a debugger that isn't its parent may attach (Yama, Linux)."""
    PR_SET_PTRACER, ANY = 0x59616D61, ctypes.c_ulong(-1)
    LIBC.prctl(PR_SET_PTRACER, ANY, 0, 0, 0)


def stacks(process: int) -> str:
    """Where each thread of a program that hangs is."""
    if not shutil.which("gdb") and os.environ.get("GITHUB_ACTIONS"):
        subprocess.run(["sudo", "apt-get", "install", "--yes", "--quiet", "gdb"], stdout=subprocess.DEVNULL)
    if not shutil.which("gdb"):
        return "no gdb here to tell where its threads are"
    try:
        return subprocess.run(
            ["gdb", "--batch", "--pid", str(process), "-ex", f"thread apply all backtrace {FRAMES}"],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, errors="replace",
            timeout=GDB_LIMIT).stdout
    except subprocess.TimeoutExpired:
        return f"gdb took more than {GDB_LIMIT} s to tell where its threads are"


def run(program: dict) -> tuple[dict, str, str, float]:
    """The program, how it failed (empty if it did not), its output and its seconds."""
    started = time.monotonic()
    hangs_at = ""
    # A file, since a program's own children can outlive it and keep a pipe open.
    with tempfile.TemporaryFile() as output:
        process = subprocess.Popen(
            program["argv"], cwd=program["cwd"], env={**program["env"], "RUST_TEST_THREADS": str(THREADS)},
            stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
            preexec_fn=let_gdb_attach if sys.platform == "linux" else None)
        try:
            code = process.wait(LIMIT)
            failure = f"exit {code}" if code else ""
        except subprocess.TimeoutExpired:
            failure = f"stopped after {LIMIT} s"
            hangs_at = f"\nIt was stopped here:\n{stacks(process.pid)}"
            process.kill()
            process.wait()
        output.seek(0)
        return program, failure, output.read().decode(errors="replace") + hangs_at, time.monotonic() - started


def not_checked(outputs: dict[str, str]) -> str:
    """What the programs drew with, and which tests that kept from checking all they are for."""
    adapters = sorted({name for output in outputs.values() for name in re.findall(r"drawn with: (.+)", output)})
    tests: dict[str, dict[str, set[str]]] = {}
    for program, output in outputs.items():
        for test, why in re.findall(r"not run: (\S+): (.+)", output):
            tests.setdefault(why, {}).setdefault(program, set()).add(test)
    lines = [f"Drawn with: {', '.join(adapters)}"] if adapters else []
    for why, by_program in sorted(tests.items()):
        lines.append(f"NOT CHECKED, in whole or in part: {why} (tests that passed all the same: {sum(map(len, by_program.values()))}):")
        lines += [f"  {program}: {', '.join(sorted(names))}" for program, names in sorted(by_program.items())]
    if any(why.startswith("no rays") for why in tests):
        lines.append("To run the ray tests on a GPU that traces rays: docs/verification.md#tests-that-trace-rays")
    return "\n".join(lines)


def main() -> None:
    if len(sys.argv) > 3 and sys.argv[1] == "--note":
        return note(sys.argv[2], sys.argv[3:])
    rays = sys.argv[1:] == ["--rays"]
    match = re.fullmatch(r"([1-9]\d*)/([1-9]\d*)", sys.argv[1] if len(sys.argv) == 2 and not rays else "1/1")
    if len(sys.argv) > 2 or not match or int(match[1]) > int(match[2]):
        sys.exit("usage: scripts/run_tests.py [SHARE/SHARES | --rays]")
    if rays:
        os.environ["RUSTY_TESTS_NEED_RAYS"] = "1"
        share, selection = [], ray_selection()
    else:
        share = shares(workspace_targets(), int(match[2]))[int(match[1]) - 1]
        selection = ["--workspace"] + [
            word for target in share for word in (target.split() if target == UNITS else ("--test", target))]
    threads = int(os.environ.get("RUST_TEST_THREADS") or os.cpu_count() or THREADS)
    at_once = int(os.environ.get("TESTS_AT_ONCE") or max(2, threads // THREADS))

    found = programs(selection)
    print(f"{len(found)} test programs, {at_once} at once", flush=True)
    # As low as the Engine lowers its workers (`worker_priority.rs`): beside
    # tests at 0 on every processor, a worker that a test waits for gets a tenth.
    os.nice(max(0, WORKERS_NICE - os.nice(0)))
    failed = []
    outputs = {}
    with ThreadPoolExecutor(at_once) as pool:
        for result in as_completed([pool.submit(run, program) for program in found]):
            program, failure, output, seconds = result.result()
            name = f"{Path(program['cwd']).name} {program['name']}"
            print(f"     Running {name} ({seconds:.1f} s)\n{output}", flush=True)
            outputs[name] = output
            if failure:
                failed.append(f"{name} ({failure})")
    if UNITS in share:
        # Neither has a test program: Cargo runs the first and only builds the second.
        for what, command in (("documentation tests", [*CARGO_TEST, "--workspace", "--doc"]),
                              ("examples", ["cargo", "build", "--workspace", "--locked", "--examples"])):
            if subprocess.run(command).returncode:
                failed.append(what)
    print(not_checked(outputs), flush=True)
    if failed:
        sys.exit("failed: " + ", ".join(sorted(failed)))


if __name__ == "__main__":
    main()
