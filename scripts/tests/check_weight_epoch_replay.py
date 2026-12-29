"""Check that the Lean comparison detects changes to fresh Rust observations."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def main(fixtures):
    runner = Path(__file__).resolve().parents[2] / "lean/.lake/build/bin/weight_epoch_replay"
    original = fixtures.read_text()

    def rejects(name, change, diagnostic):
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

    def activation(case):
        return next(e for e in case["events"] if e["wave"] == case["effective"])

    rejects("activation", lambda c: activation(c).update(snapshot=c["events"][0]["snapshot"]),
            "snapshot mismatch")
    rejects("activation", lambda c: activation(c).update(hash=c["leader"]), "candidate mismatch")
    rejects("activation", lambda c: activation(c).update(decision="not_finalized"), "finality mismatch")
    rejects("activation", lambda c: c["result"]["blocks"].pop(), "activation: Rust")
    rejects("activation", lambda c: c["result"].update(anchor=c["leader"]), "activation: Rust")
    rejects("after", lambda c: c["events"].remove(activation(c)), "incomplete activation trace")
    rejects("restart", lambda c: c["result"]["blocks"].reverse(), "history changed across restart")
    rejects("reordered", lambda c: c["result"].update(error="BoundaryNotFinal"), "PrefixMismatch")
    print("8 altered epoch observations rejected")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
