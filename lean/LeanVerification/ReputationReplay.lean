/- Structural PoR replay. The evaluator has no access to the expectations. -/
import LeanVerification.ReputationRef
import LeanVerification.SlashingReplay

namespace CordialMiners.ReputationReplay
open Lean ReputationRef SlashingReplay

structure Input where
  config : ReputationRef.Config
  round : Nat
  previous : PenaltyReputationState
  ratings : List Rating
  events : PenaltyTransitionEvents structuralContext
  authorized : List NodeId

private def parseConfig (j : Json) : Except String ReputationRef.Config := do
  fields j ["scale", "initial", "alpha", "minimum_rating", "maximum_rating",
    "missing_entry_policy", "threshold", "base_penalty", "gamma"]
  let policy ← match (← j.getObjValAs? String "missing_entry_policy") with
    | "carry_forward" => pure Policy.carryForward
    | "neutral" => pure Policy.neutral
    | "reject" => pure Policy.reject
    | _ => throw "unknown missing-entry policy"
  pure ⟨← number j "scale", ← number j "initial", ← number j "alpha",
    ← number j "minimum_rating", ← number j "maximum_rating", policy,
    ← number j "threshold", ← number j "base_penalty", ← number j "gamma"⟩

private def parseRating (r : Json) : Except String Rating := do
  fields r ["round", "rater", "recipient", "score", "signature"]
  let signature ← r.getObjValAs? (List Nat) "signature"
  if signature.any (· > 255) then throw "signature byte exceeds u8"
  pure ⟨← number r "round", ← number r "rater", ← number r "recipient",
    ← number r "score", signature⟩

private def parseInput (j : Json) : Except String Input := do
  fields j ["name", "config", "round", "previous", "ratings", "events", "authorized", "expected"]
  let config ← parseConfig (← j.getObjVal? "config")
  let previous ← parseSnapshot (← j.getObjVal? "previous")
  if ¬ previous.model.WellFormed then throw "malformed prior snapshot"
  let ratings ← (← j.getObjValAs? (List Json) "ratings").mapM parseRating
  let authorized ← j.getObjValAs? (List Nat) "authorized"
  if authorized.any (· > u64Max) then throw "authorized id exceeds u64"
  pure ⟨config, ← number j "round", previous.model, ratings,
    ← parseEvents (← j.getObjVal? "events"), authorized⟩

private def ratingRows (rs : List Rating) : Json :=
  toJson (rs.map fun r => Json.mkObj [
    ("round", toJson r.round), ("rater", toJson r.rater), ("recipient", toJson r.recipient),
    ("score", toJson r.score), ("signature", toJson r.signature)])

private def normalizedRows (rs : Normalized) : Json :=
  toJson (rs.map fun (r, score) => [r.rater, r.recipient, r.score, score])

private def snapshotJson (s : PenaltyReputationState) : Json :=
  let rows := s.validatorIds.map fun id =>
    let a := s.account id
    Json.mkObj [("id", toJson id), ("active", toJson a.activeReputation),
      ("retained", toJson a.retainedReputation), ("excluded", toJson a.excluded)]
  Json.mkObj [("round", toJson s.round), ("entries", toJson rows)]

abbrev Results := List (String × Json)
private abbrev Capture := ExceptT Unit (StateM Results)

/-- Record exactly the executed prefix, including the first rejection. -/
private def stage {α : Type} (key : String) (value : Except String α) (encode : α → Json) :
    Capture α := do
  match value with
  | .error reason =>
    modify ((key, toJson reason) :: ·)
    throw ()
  | .ok result =>
    modify ((key, encode result) :: ·)
    pure result

private def pipeline (i : Input) : Capture Unit := do
  let c := i.config
  let prev := i.previous
  stage "config" (validate c) (fun _ => toJson "ok")
  stage "events" (validateEvents i.round i.events) (fun _ => toJson "ok")
  let b ← stage "batch" (batch c i.round i.ratings) ratingRows
  let m ← stage "matrix" (matrix i.round b) ratingRows
  let n ← stage "normalized" (normalize c.scale m) normalizedRows
  let rank ← stage "rank" (liquidRank c.scale prev n) toJson
  let blended ← stage "blended" (blend c i.round prev rank) toJson
  let clamped ← stage "clamped" (clamp c prev rank blended) toJson
  let next ← stage "candidate" (.ok (candidate i.round prev clamped)) snapshotJson
  let participants := b.flatMap fun r => [r.rater, r.recipient]
  let successor ← stage "slashing"
    ((SlashingRef.transition c.slashing c.gamma prev next i.events participants).mapError category)
    snapshotJson
  let _ ← stage "weights" (authorizedWeights successor i.authorized) toJson

def evaluate (i : Input) : Results :=
  ((pipeline i).run.run []).2.reverse

/-- Reordering admitted ratings cannot change any stage result, including
a later rejection. Invalid raw batches can have order-dependent first errors. -/
theorem evaluate_permutation (i : Input) {xs ys a b : List Rating} (perm : xs.Perm ys)
    (ha : batch i.config i.round xs = .ok a) (hb : batch i.config i.round ys = .ok b) :
    evaluate { i with ratings := xs } = evaluate { i with ratings := ys } := by
  have same := canonical_unique perm (batch_canonical ha) (batch_canonical hb)
  subst b
  simp only [evaluate, pipeline, ha, hb]

private def checkFixture (j : Json) : Except String String := do
  let name ← j.getObjValAs? String "name"
  let input ← (parseInput j).mapError (fun e => s!"{name}: {e}")
  let actual := evaluate input
  let expected ← j.getObjVal? "expected"
  for (key, value) in actual do
    let want ← (expected.getObjVal? key).mapError (fun _ => s!"{name}/{key}: missing expectation")
    if value != want then throw s!"{name}/{key}: got {value.compress}, expected {want.compress}"
  for (key, _) in (← expected.getObj?).toList do
    if key ∉ actual.map Prod.fst then throw s!"{name}/{key}: unexpected expectation after rejection"
  pure name

def replay (suite : Json) : Except String (List String) := do
  fields suite ["schema_version", "fixtures"]
  if (← number suite "schema_version") != 1 then throw "unsupported reputation schema"
  let fixtures ← suite.getObjValAs? (List Json) "fixtures"
  if fixtures.isEmpty then throw "empty reputation suite"
  let names ← fixtures.mapM checkFixture
  if ¬ names.Pairwise (· < ·) then throw "fixture names must be unique and sorted"
  pure names

end CordialMiners.ReputationReplay
