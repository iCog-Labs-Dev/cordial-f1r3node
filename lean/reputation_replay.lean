import LeanVerification.ReputationReplay

def main (args : List String) : IO Unit := do
  let path ← match args with
    | [] => pure "reputation/fixtures.v1.json"
    | [path] => pure path
    | _ => throw (IO.userError "usage: reputation_replay [fixtures.json]")
  match Lean.Json.parse (← IO.FS.readFile path) >>= CordialMiners.ReputationReplay.replay with
  | .error reason =>
    IO.eprintln s!"reputation conformance FAILED: {reason}"
    IO.Process.exit 1
  | .ok names => IO.println s!"{names.length} reputation fixtures conform"
