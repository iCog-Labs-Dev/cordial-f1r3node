"""Check that the Lean comparison detects changes to fresh Rust observations."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def main(fixtures):
    runner = Path(__file__).resolve().parents[2] / "lean/.lake/build/bin/weight_epoch_replay"
    original = fixtures.read_text()
    rejected = 0

    def rejects(name, change, diagnostic):
        nonlocal rejected
        cases = json.loads(original)
        change(next(case for case in cases if case["name"] == name))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "changed.json"
            path.write_text(json.dumps(cases))
            result = subprocess.run(
                [runner, path], capture_output=True, text=True, timeout=30
            )
        if result.returncode != 1 or diagnostic not in result.stderr:
            raise AssertionError(f"{name} expected {diagnostic!r}, got {result}")
        rejected += 1

    def activation(case):
        return next(e for e in case["events"] if e["wave"] == case["effective"])

    rejects("activation", lambda c: activation(c).update(snapshot=c["events"][0]["snapshot"]),
            "snapshot mismatch")
    rejects("activation", lambda c: activation(c).update(hash=c["leader"]), "candidate mismatch")
    rejects("activation", lambda c: activation(c).update(decision="not_finalized"), "finality mismatch")
    rejects("activation", lambda c: c["result"]["blocks"].pop(), "activation: Rust")
    rejects("activation", lambda c: c["result"].update(anchor=c["leader"]), "activation: Rust")
    rejects("restart", lambda c: c["result"]["blocks"].reverse(), "history changed across restart")
    rejects("reordered", lambda c: c["result"].update(error="BoundaryNotFinal"), "PrefixMismatch")

    # Drop each call separately, including calls made before a rejection.
    # An early exit with no calls must reject a stray observation too.
    cases = json.loads(original)
    stray = next(event for case in cases for event in case["events"])
    for case in cases:
        name = case["name"]
        diagnostic = f"{name}: finality trace mismatch"
        for i in range(len(case["events"])):
            rejects(name, lambda c, i=i: c["events"].pop(i), diagnostic)
        extra = case["events"][0] if case["events"] else stray
        rejects(name, lambda c, extra=extra: c["events"].append(extra), diagnostic)

    # Keep the count unchanged but alter the order or repeat a valid decision.
    def repeat_first(case):
        case["events"][1] = case["events"][0]

    rejects("before", lambda c: c["events"].reverse(), "before: finality trace mismatch")
    rejects("restart", repeat_first, "restart: finality trace mismatch")
    print(f"{rejected} altered epoch observations rejected")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
