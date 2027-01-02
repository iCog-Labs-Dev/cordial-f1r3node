import LeanVerification.Replay
import LeanVerification.WeightEpoch

open Lean CordialMiners CordialMiners.WeightEpoch

namespace EpochReplay

structure InputBlock where
  creator : Nat
  hash : String
  round : Nat
  parents : List String
  deriving FromJson

structure Observation where
  wave : Nat
  wavelength : Nat
  hash : String
  decision : String
  snapshot : String
  deriving FromJson

structure Case where
  name : String
  dag : List InputBlock
  leaders : List NodeId
  wavelength : Nat
  old : List (NodeId × Nat)
  next : List (NodeId × Nat)
  ejected : List NodeId
  effective : Nat
  leader : String
  sealedOrder : List String
  events : List Observation
  result : Json
  deriving FromJson

private def resolve (dag : ReplayDag) (hash : String) : Except String BlockId :=
  match dag.formalId? hash with
  | some id => .ok id
  | none => .error s!"unknown block {hash}"

private def load (c : Case) : Except String (View × Boundary) := do
  let old : Snapshot := ⟨c.old, []⟩
  let next : Snapshot := ⟨c.next, c.ejected⟩
  -- Fixture IDs are single bytes with one decimal digit, rendered as 01, 02, ...
  if (old.nodes ++ next.nodes).any (· > 9) || c.leaders.any (fun n => n ∉ old.nodes) then
    throw "invalid fixture validator"
  let mut dag := ReplayDag.empty
  for block in c.dag do
    if block.hash.isEmpty then throw "missing block hash"
    dag ← dag.insertBlock (fun s => s.toNat?.filter old.nodes.contains) c.wavelength
      ⟨"", none, some block.round, block.hash, block.parents, [], toString block.creator, none⟩
  let key := fun id => (dag.findFormal? id).map ReplayedBlock.rustHash |>.getD ""
  let view : View := ⟨dag.blocklace, dag.valid, dag.domain,
    key, c.wavelength, fun wave => c.leaders[wave]?⟩
  pure (view, ⟨old, next, c.effective, ← resolve dag c.leader,
    ← c.sealedOrder.mapM (resolve dag)⟩)

private def traceConfig (s : Snapshot) : ReplayConfig :=
  let config : ReplayConfig :=
    ⟨"fnv1a64-v1", "", 1, s.rows.map (fun (id, w) => ⟨s!"0{id}", w⟩), []⟩
  { config with weightTableHash := computeWeightTableHash config }

private def reason : WeightEpoch.Error → String
  | .invalidBoundary => "InvalidBoundary"
  | .validatorSetMismatch => "ValidatorSetMismatch"
  | .boundaryNotFinal => "BoundaryNotFinal"
  | .prefixMismatch => "PrefixMismatch"
  | .leaderOutsideBoundary => "LeaderOutsideBoundary"
  | .ordering => "Ordering"
  | .invalidSnapshot => "InvalidSnapshot"
  | .conflictingRecord => "ConflictingRecord"

private def check (c : Case) (expected : Option (Case × Boundary)) : Except String Boundary := do
  let (v, b) ← load c
  for event in c.events do
    let w := event.wave
    if event.wavelength != v.wavelength then throw s!"wave {w} wavelength mismatch"
    if event.snapshot != (traceConfig (b.snapshot w)).weightTableHash then
      throw s!"wave {w} snapshot mismatch"
    let candidates := v.domain.filter fun id =>
      creatorOf v.B id == v.select w && blockDepth v.B v.valid id == w * v.wavelength
    if candidates.map v.key != [event.hash] then throw s!"wave {w} candidate mismatch"
    let final := (decision v b w).map v.key
    let status := if final == some event.hash then "finalized" else "not_finalized"
    if event.decision != status then throw s!"wave {w} finality mismatch"
  let run ← if c.name == "restart" then do
      let some (prior, saved) := expected | throw "missing pre-restart record"
      -- Formal IDs abstract the payload. Also check the concrete Rust identities.
      if prior.leader != c.leader || prior.sealedOrder != c.sealedOrder || prior.result != c.result then
        throw "concrete history changed across restart"
      pure (recover v saved b)
    else pure (replay v b)
  let actual ← match run with
    | .error err => pure (Json.mkObj [("error", toJson (reason err))])
    | .ok output => do
      let waves := c.events.map Observation.wave
      if v.wave b.leader ∉ waves || v.wave output.anchor ∉ waves then throw "missing anchor decision"
      if c.name == "activation" then
        if (v.finalAt b.next 1).isSome || (v.finalAt b.old 2).isSome then
          throw "wrong snapshot should reverse both decisions"
      pure (Json.mkObj [("anchor", toJson (v.key output.anchor)),
                        ("blocks", toJson (output.blocks.map v.key))])
  if actual != c.result then throw s!"Rust {c.result.compress}, Lean {actual.compress}"
  if c.name == "restart" then
    -- Epoch projection may keep a zero, but the ordinary sidecar still must reject it.
    unless (validateConfig (traceConfig b.next) matches .error "validator weights must be positive") do
      throw "single-snapshot validation changed"
    let conflict := { b with next := b.old }
    unless (recover v b conflict matches .error .conflictingRecord) do
      throw "conflicting record accepted"
    unless (recover v b { b with sealedOrder := b.sealedOrder.reverse } matches .error .conflictingRecord) do
      throw "changed recovery prefix accepted"
    if b.next.ejected != [3] || b.next.bonds 3 != 0 || 3 ∉ b.next.nodes then
      throw "ejected member lost or reweighted"
  if c.name == "delayed" then
    unless (recover v b b matches .error .invalidBoundary) do
      throw "durable recovery requires an adjacent wave"
  pure b

/-- Expected ComputeFinality calls in execution order. Validate the seal and
its history first, then scan eligible waves newest first. Early boundary
errors precede all calls. List equality also checks the exact event count. -/
private def expectedTraces : List (String × List Nat) :=
  [("before",      [1, 0]),
   ("activation",  [1, 0, 2]),
   ("after",       [1, 0, 3, 2]),
   ("restart",     [1, 0, 3, 2]),
   ("unchanged",   [1, 0, 2]),
   ("pending",     [1, 0, 2]),
   ("delayed",     [1, 0]),
   ("three-round", [0, 1]),
   ("reordered",   [1, 0]),
   ("past",        []),
   ("membership",  []),
   ("not-final",   [1]),
   ("fork",        [0, 1])]

def suite (input : String) : Except String (List String) := do
  let cases ← fromJson? (α := List Case) (← Json.parse input)
  let names := cases.map Case.name
  if names != expectedTraces.map Prod.fst then
    throw "unexpected or incomplete epoch suite"
  let mut saved := none
  for c in cases, (_, expected) in expectedTraces do
    let waves := c.events.map Observation.wave
    if waves != expected then
      throw (s!"{c.name}: finality trace mismatch, expected waves {expected} (count {expected.length}), " ++
        s!"got {waves} (count {waves.length})")
    match check c saved with
    | .error message => throw s!"{c.name}: {message}"
    | .ok b => if c.name == "after" then saved := some (c, b)
  pure names

end EpochReplay

def main (args : List String) : IO Unit := do
  let [path] := args | throw (IO.userError "usage: weight_epoch_replay cases.json")
  match EpochReplay.suite (← IO.FS.readFile path) with
  | .error message => throw (IO.userError message)
  | .ok cases =>
    for name in cases do IO.println s!"[weight epoch/{name}] PASS"
    IO.println s!"{cases.length} Rust/Lean epoch cases conform"
