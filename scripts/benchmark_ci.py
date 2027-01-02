"""Run the manual benchmark workflow from its main checkout on a fresh runner."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
# Each checkout must be a sibling of the pinned f1r3node-rust dependency.
WORKSPACE = ROOT.parent
RESULTS = WORKSPACE / "results"

SUITES = {
    "consensus": ["--package", "cordial-miners-core"],
    "por": ["--package", "cordial-por", "--bench", "reputation"],
    "por_checkpoint": ["--package", "cordial-f1r3node-adapter", "--bench", "por_checkpoint"],
    "weight_epoch": ["--package", "cordial-f1r3node-adapter", "--bench", "weight_epoch"],
}
GROUPS = {
    "consensus": ("consensus",),
    "por": ("por", "por_checkpoint"),
    "weights": ("weight_epoch",),
    "both": tuple(SUITES),
}


def resolve_commit(value):
    if not re.fullmatch(r"[0-9a-fA-F]{40}", value):
        raise ValueError(f"Expected a full 40-character commit SHA, got {value!r}")
    sha = value.lower()
    if subprocess.check_output(["git", "cat-file", "-t", sha], cwd=ROOT, text=True).strip() != "commit":
        raise ValueError(f"{sha} is not a commit")
    return sha


def medians(directory):
    """Use full Criterion IDs since filenames can be truncated or sanitized."""
    values = {}
    for path in directory.glob("criterion/**/new/benchmark.json"):
        case = json.loads(path.read_text())["full_id"]
        estimates = json.loads(path.with_name("estimates.json").read_text())
        if case in values:
            raise ValueError(f"Duplicate Criterion case in {directory}: {case}")
        values[case] = estimates["median"]["point_estimate"]
    if not values:
        raise ValueError(f"No Criterion measurements found in {directory}")
    return values


def measure(role, sha, suites):
    checkout = WORKSPACE / role
    subprocess.run(["git", "worktree", "add", "--detach", checkout, sha], cwd=ROOT, check=True)
    values = {}
    for suite in suites:
        output = RESULTS / role / suite
        print(f"Measuring {role} {sha} / {suite}", flush=True)
        # The wrapper archives the complete Criterion tree, including any old
        # results. Start clean and reclaim build space after each archive.
        with tempfile.TemporaryDirectory(prefix="benchmark-") as target:
            subprocess.run(
                [sys.executable, "scripts/benchmark.py", *SUITES[suite], "--output", output],
                cwd=checkout, env={**os.environ, "CARGO_TARGET_DIR": target}, check=True,
            )
        for case, median in medians(output).items():
            values[(suite, case)] = median
    return values


def comparison(baseline, candidate):
    rows = [
        "Median latency per iteration. Positive deltas mean slower. "
        "Missing cases and zero baselines have no percentage.",
        "",
        "| Suite | Criterion ID | Baseline (ns) | Candidate (ns) | Change |",
        "| --- | --- | ---: | ---: | ---: |",
    ]
    for key in sorted(baseline.keys() | candidate.keys()):
        suite, case = key
        before, after = baseline.get(key), candidate.get(key)
        if before is None:
            change = "added"
        elif after is None:
            change = "removed"
        elif before == 0:
            change = "n/a"
        else:
            change = f"{(after / before - 1):+.2%}"
        old = "—" if before is None else f"{before:.3f}"
        new = "—" if after is None else f"{after:.3f}"
        case = case.replace("|", r"\|")
        rows.append(f"| {suite} | `{case}` | {old} | {new} | {change} |")
    return "\n".join(rows) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", choices=GROUPS, required=True)
    parser.add_argument("--baseline")
    parser.add_argument("--candidate", required=True)
    args = parser.parse_args()
    revisions = {}
    if args.baseline:
        revisions["baseline"] = resolve_commit(args.baseline)
    revisions["candidate"] = resolve_commit(args.candidate)

    RESULTS.mkdir()
    suites = GROUPS[args.group]
    manifest = {
        "group": args.group,
        "suites": {suite: SUITES[suite] for suite in suites},
        "revisions": revisions,
        "runner": {key: os.environ.get(key) for key in (
            "RUNNER_NAME", "RUNNER_OS", "RUNNER_ARCH", "ImageOS", "ImageVersion",
            "GITHUB_REPOSITORY", "GITHUB_SHA", "GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT",
            "RUSTUP_TOOLCHAIN",
        )},
    }
    (RESULTS / "run.json").write_text(json.dumps(manifest, indent=2) + "\n")
    summary = [f"## {args.group} benchmarks", "", "Informational only. No latency thresholds.", ""]
    results = {}
    for role, sha in revisions.items():
        results[role] = measure(role, sha, suites)
        summary.append(f"- {role}: `{sha}` ({len(results[role])} Criterion cases)")
    header = "\n".join(summary) + "\n\n"
    if "baseline" in results:
        table = comparison(results["baseline"], results["candidate"])
        (RESULTS / "comparison.md").write_text(header + table)
        header += "See `comparison.md` in the artifact for per-case median changes.\n"
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as report:
            report.write(header)


if __name__ == "__main__":
    main()
