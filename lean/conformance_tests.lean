import LeanVerification.Replay
import LeanVerification.OrderingEquivocationWavelength3Examples

open CordialMiners

private def replaceFirst (events : List TraceEvent)
    (replacement : TraceEvent → Option TraceEvent) : Option (List TraceEvent) :=
  match events with
  | [] => none
  | event :: rest =>
      match replacement event with
      | some changed => some (changed :: rest)
      | none => (event :: ·) <$> replaceFirst rest replacement

private def mustReplace (events : List TraceEvent)
    (replacement : TraceEvent → Option TraceEvent) : List TraceEvent :=
  (replaceFirst events replacement).getD events

private def replaceSecondTau (events : List TraceEvent)
    (replacement : RunTauOrderEvent → RunTauOrderEvent) : List TraceEvent :=
  let rec go : List TraceEvent → Nat → List TraceEvent
    | [], _ => []
    | .runTauOrder tau :: rest, seen =>
        if seen == 1 then .runTauOrder (replacement tau) :: go rest 2
        else .runTauOrder tau :: go rest (seen + 1)
    | event :: rest, seen => event :: go rest seen
  go events 0

private def removeWhere (events : List TraceEvent) (predicate : TraceEvent → Bool) : List TraceEvent :=
  events.filter fun event => !predicate event

private def copyRunOneOutputs (events : List TraceEvent) : List TraceEvent :=
  events.map fun event =>
    match event with
    | .emitOutput output =>
        let runOne := events.findSome? fun
          | .emitOutput first => if first.wave == 1 && first.outputIndex == output.outputIndex then some first else none
          | _ => none
        match runOne with
        | some first => .emitOutput { first with wave := output.wave }
        | none => event
    | other => other

private def containsText (value fragment : String) : Bool :=
  (value.splitOn fragment).length > 1

private def isError : Except ε α → Bool
  | .error _ => true
  | .ok _ => false

private def expectFailure (name expected : String) (config : ReplayConfig)
    (events : List TraceEvent) : IO Bool := do
  match replayEvents config events with
  | .ok _ =>
      IO.println s!"[negative/{name}] FAIL: mutated trace was accepted"
      pure false
  | .error reason =>
      if containsText reason expected then
        IO.println s!"[negative/{name}] rejected ✓"
        pure true
      else
        IO.println s!"[negative/{name}] FAIL: unexpected diagnostic: {reason}"
        pure false

private def expectCheckedFailure (name expected label : String) (config : ReplayConfig)
    (events : List TraceEvent) : IO Bool := do
  match replayChecked label config events with
  | .ok _ =>
      IO.println s!"[negative/{name}] FAIL: mutated trace was accepted"
      pure false
  | .error reason =>
      if containsText reason expected then
        IO.println s!"[negative/{name}] rejected ✓"
        pure true
      else
        IO.println s!"[negative/{name}] FAIL: unexpected diagnostic: {reason}"
        pure false

private def changedEvents (name : String) (original mutated : List TraceEvent) : IO Bool := do
  if original == mutated then
    IO.println s!"[negative/{name}] FAIL: mutation made no change"
    pure false
  else
    pure true

private def loadScenario (base label : String) : IO (Except String (ReplayConfig × List TraceEvent)) := do
  let config ← readReplayConfig s!"{base}/{label}.weights.json"
  let events ← readTraceFile s!"{base}/{label}.json"
  pure <| Prod.mk <$> config <*> events

private def delayedNegativeTests (base : String) : IO Bool := do
  let loaded ← loadScenario base "delayed_equivocation"
  match loaded with
  | .error reason =>
      IO.println s!"[negative/delayed-setup] FAIL: {reason}"
      pure false
  | .ok (config, events) =>
    match replayChecked "delayed_equivocation" config events with
    | .error reason =>
        IO.println s!"[negative/delayed-baseline] FAIL: {reason}"
        pure false
    | .ok _ =>
      IO.println "[negative/delayed-baseline] accepted ✓"
      let tauRuns := events.filterMap fun
        | .runTauOrder tau => some tau
        | _ => none
      let some firstTau := tauRuns[0]? | return false
      let secondLeader := (tauRuns[1]?).map (·.latestLeaderHash) |>.getD ""
      let waveZeroLeader := config.leader 0
      let waveZeroLeaderHash := events.findSome? fun
        | .insertBlock block =>
            if block.round == some 0 && (config.nodeIndex? block.creator) == waveZeroLeader
            then some block.blockHash else none
        | _ => none
      let some waveZeroLeaderHash := waveZeroLeaderHash | return false
      let staleFirstRun := mustReplace events fun
        | .runTauOrder tau => some <| .runTauOrder { tau with latestLeaderHash := waveZeroLeaderHash }
        | _ => none
      let branchB := (events.findSome? fun
        | .detectEquivocation fork => fork.conflictingBlockHashes[1]?
        | _ => none).getD ""
      let bothBranches := replaceSecondTau events (fun tau =>
        { tau with orderedBlockHashes := tau.orderedBlockHashes ++ [branchB], outputLen := tau.outputLen + 1 })
      let rewrittenBlock := replaceSecondTau events (fun tau =>
        let hashes := match tau.orderedBlockHashes with
          | first :: second :: rest => second :: first :: rest
          | other => other
        { tau with orderedBlockHashes := hashes })
      let truncated := match events.reverse.find? fun
          | .emitOutput _ => true
          | _ => false with
        | some output => events.filter fun event => event != output
        | none => events
      let missingFork := removeWhere events fun
        | .detectEquivocation _ => true
        | _ => false
      let missingFinality := removeWhere events fun
        | .computeFinality _ => true
        | _ => false
      let missingOrdering := removeWhere events fun
        | .runTauOrder _ => true
        | _ => false
      let missingOutput := removeWhere events fun
        | .emitOutput _ => true
        | _ => false
      let missingSecondLeaderFinality := removeWhere events fun
        | .computeFinality finality => finality.decision == "finalized" && finality.blockHash == secondLeader
        | _ => false
      let copiedRunOne := copyRunOneOutputs <| replaceSecondTau events fun _ => firstTau
      let missingSecondLeaderObservation := events.map fun event =>
        match event with
        | .insertBlock block =>
            if block.blockHash == secondLeader then
              .insertBlock { block with
                parentHashes := block.parentHashes.filter fun hash => hash != branchB }
            else event
        | other => other
      let firstLeader := firstTau.latestLeaderHash
      let branchInsert := events.findSome? fun
        | .insertBlock block =>
            if block.blockHash == branchB then some (.insertBlock block) else none
        | _ => none
      let firstLeaderObservesBranchB := match branchInsert with
        | none => events
        | some branchEvent =>
            let withoutBranch := events.filter fun event =>
              match event with
              | .insertBlock block => block.blockHash != branchB
              | _ => true
            withoutBranch.flatMap fun event =>
              match event with
              | .insertBlock block =>
                  if block.blockHash == firstLeader then
                    [branchEvent, .insertBlock { block with
                      parentHashes := block.parentHashes ++ [branchB] }]
                  else [event]
              | other => [other]
      let mutations := [
        ("both-branches", bothBranches), ("rewritten-block", rewrittenBlock),
        ("truncated-run", truncated), ("missing-fork", missingFork),
        ("missing-finality", missingFinality), ("missing-ordering", missingOrdering),
        ("missing-output", missingOutput),
        ("missing-second-leader-finality", missingSecondLeaderFinality),
        ("copied-run-one", copiedRunOne), ("stale-first-run", staleFirstRun),
        ("second-leader-missing-observation", missingSecondLeaderObservation),
        ("first-leader-observes-branch-b", firstLeaderObservesBranchB)]
      let mut changedOk := true
      for (name, mutated) in mutations do
        changedOk := (← changedEvents name events mutated) && changedOk
      if !changedOk then return false
      let results ← [
        expectCheckedFailure "both-branches" "fork violation" "delayed_equivocation" config bothBranches,
        expectCheckedFailure "rewritten-block" "prefix violation" "delayed_equivocation" config rewrittenBlock,
        expectCheckedFailure "truncated-run" "end of trace after emitting" "delayed_equivocation" config truncated,
        expectCheckedFailure "missing-fork" "missing required" "delayed_equivocation" config missingFork,
        expectCheckedFailure "missing-finality" "missing required" "delayed_equivocation" config missingFinality,
        expectCheckedFailure "missing-ordering" "missing required" "delayed_equivocation" config missingOrdering,
        expectCheckedFailure "missing-output" "missing required" "delayed_equivocation" config missingOutput,
        expectCheckedFailure "missing-second-leader-finality" "missing required" "delayed_equivocation" config missingSecondLeaderFinality,
        expectCheckedFailure "copied-run-one" "stale leader" "delayed_equivocation" config copiedRunOne,
        expectCheckedFailure "stale-first-run" "stale leader" "delayed_equivocation" config staleFirstRun,
        expectCheckedFailure "second-leader-missing-observation" "fork observation" "delayed_equivocation" config missingSecondLeaderObservation,
        expectCheckedFailure "first-leader-observes-branch-b" "fork observation" "delayed_equivocation" config firstLeaderObservesBranchB
      ].mapM id
      pure (results.all id)

private def visibleObservationNegativeTests (base : String) : IO Bool := do
  let loaded ← loadScenario base "visible_equivocation"
  match loaded with
  | .error reason =>
      IO.println s!"[negative/visible-setup] FAIL: {reason}"
      pure false
  | .ok (config, events) =>
    match replayChecked "visible_equivocation" config events with
    | .error reason =>
        IO.println s!"[negative/visible-baseline] FAIL: {reason}"
        pure false
    | .ok _ =>
      IO.println "[negative/visible-baseline] accepted ✓"
      let branchB := (events.findSome? fun
        | .detectEquivocation fork => fork.conflictingBlockHashes[1]?
        | _ => none).getD ""
      let missingObservation := events.map fun event =>
        match event with
        | .insertBlock block =>
            .insertBlock { block with
              parentHashes := block.parentHashes.filter fun hash => hash != branchB }
        | other => other
      if !(← changedEvents "visible-missing-observation" events missingObservation) then
        return false
      -- The wave-zero leader emits the same first block but sees neither branch.
      let earlierLeader := { config with leaders := ⟨0, "01"⟩ :: config.leaders }
      -- Keep output events consistent with the run while leaving finality at wave 1.
      let wrongWave : List TraceEvent := events.map fun
        | .runTauOrder run => .runTauOrder { run with wave := run.wave + 1 }
        | .emitOutput output => .emitOutput { output with wave := output.wave + 1 }
        | event => event
      let results ← [
        expectCheckedFailure "visible-missing-observation" "fork observation"
          "visible_equivocation" config missingObservation,
        expectCheckedFailure "visible-earlier-leader" "fork observation: emitting leader"
          "visible_equivocation" earlierLeader events,
        expectCheckedFailure "visible-wrong-wave" "earlier finalized compute_finality"
          "visible_equivocation" config wrongWave
      ].mapM id
      pure (results.all id)

private def parserTests (base : String) : IO Bool := do
  let schema ← readTraceFile s!"{base}/schema_all_events.json"
  let coverageOk := match schema with
    | .ok [
        .createBlock _, .validateBlock _, .insertBlock _, .bufferBlock buffer,
        .resolveMissingParent _, .detectEquivocation _, .acceptApproval _,
        .buildThresholdCertificate _, .computeFinality _, .runTauOrder _,
        .emitOutput _, .sendPackage _, .deliverPackage _, .schedulerTick _,
        .runWaveTask _] => buffer.wave.isNone && buffer.round.isNone
    | _ => false
  let malformed := isError (parseLine "{")
  let unknown := isError (parseLine "{\"event\":\"future_event\"}")
  let missing := isError (parseLine
    "{\"event\":\"scheduler_tick\",\"node_id\":\"n\",\"tick\":1}")
  let wrongType := isError (parseLine
    "{\"event\":\"scheduler_tick\",\"node_id\":\"n\",\"tick\":\"one\",\"wave\":null}")
  let extra := isError (parseLine
    "{\"event\":\"scheduler_tick\",\"node_id\":\"n\",\"tick\":1,\"wave\":null,\"extra\":0}")
  let escaped := match parseLine
      "{\"event\":\"scheduler_tick\",\"node_id\":\"quoted\\\"node\",\"tick\":1,\"wave\":null}" with
    | .ok (.schedulerTick event) => event.nodeId == "quoted\"node"
    | _ => false
  let nullWeight := match parseLine
      "{\"event\":\"compute_finality\",\"node_id\":\"n\",\"wave\":0,\"wavelength\":3,\"block_hash\":\"b\",\"decision\":\"not_finalized\",\"certificate_id\":null,\"output_prefix_hash\":null,\"weight_table_hash\":null}" with
    | .ok (.computeFinality event) => event.weightTableHash.isNone
    | _ => false
  let blank := isError (parseLine "")
  let ok := coverageOk && malformed && unknown && missing && wrongType && extra && escaped && nullWeight && blank
  IO.println s!"[parser/all-15-and-errors] {if ok then "PASS ✓" else "FAIL"}"
  if !ok then
    IO.println s!"  coverage={coverageOk}, malformed={malformed}, unknown={unknown}, missing={missing}, wrongType={wrongType}, extra={extra}, escaped={escaped}, nullWeight={nullWeight}, blank={blank}, schema={reprStr schema}"
  pure ok

private def negativeTests (base : String) : IO Bool := do
  let normal ← loadScenario base "normal"
  let equivocation ← loadScenario base "equivocation"
  let lowStake ← loadScenario base "low_stake"
  match normal, equivocation, lowStake with
  | .ok (normalConfig, normalEvents), .ok (equivConfig, equivEvents),
      .ok (lowConfig, lowEvents) =>
    let invalidFinality := mustReplace normalEvents fun
      | .computeFinality event => some (.computeFinality { event with decision := "not_finalized" })
      | _ => none
    let insufficientQuorum := mustReplace normalEvents fun
      | .buildThresholdCertificate event => some (.buildThresholdCertificate
          { event with approvers := ["01"], approverCount := 1, approverWeight := 100 })
      | _ => none
    let invalidCertificate := mustReplace normalEvents fun
      | .buildThresholdCertificate event => some (.buildThresholdCertificate
          { event with certificateId := "broken-certificate" })
      | _ => none
    let duplicateApprover := mustReplace normalEvents fun
      | .buildThresholdCertificate event => some (.buildThresholdCertificate
          { event with approvers := event.approvers ++ event.approvers })
      | _ => none
    let duplicateEvidence := mustReplace normalEvents fun
      | .buildThresholdCertificate event => some (.buildThresholdCertificate
          { event with approverHashes := event.approverHashes ++ event.approverHashes })
      | _ => none
    let falseEquivocation := mustReplace equivEvents fun
      | .detectEquivocation event => some (.detectEquivocation
          { event with equivocator := "01" })
      | _ => none
    let missingPredecessor := mustReplace normalEvents fun
      | .insertBlock event => some (.insertBlock
          { event with round := some 1, parentHashes := ["missing-parent"] })
      | _ => none
    let incorrectTau := mustReplace normalEvents fun
      | .runTauOrder event => some (.runTauOrder
          { event with orderedBlockHashes := ["wrong-block"] })
      | _ => none
    let incorrectOutput := mustReplace normalEvents fun
      | .emitOutput event => some (.emitOutput
          { event with outputPrefixHash := "wrong-prefix" })
      | _ => none
    let wrongWeightHash := mustReplace normalEvents fun
      | .computeFinality event => some (.computeFinality
          { event with weightTableHash := "wrong-weights" })
      | _ => none
    -- A separate semantic negative case: a false finalized claim over the
    -- low-stake execution. The actual compiled Rust threshold mutation is
    -- exercised by scripts/quorum_threshold_mutation_test.sh.
    let lowStakeFalseFinality := mustReplace lowEvents fun
      | .computeFinality event => some (.computeFinality
          { event with decision := "finalized", certificateId := some "mutated" })
      | _ => none
    let checks ← [
      expectFailure "invalid-finality" "finality mismatch" normalConfig invalidFinality,
      expectFailure "insufficient-quorum" "insufficient quorum" normalConfig insufficientQuorum,
      expectFailure "invalid-certificate" "certificate id mismatch" normalConfig invalidCertificate,
      expectFailure "duplicate-approver" "certificate repeats an approver" normalConfig duplicateApprover,
      expectFailure "duplicate-evidence" "certificate repeats an evidence block" normalConfig duplicateEvidence,
      expectFailure "false-equivocation" "belongs to" equivConfig falseEquivocation,
      expectFailure "missing-predecessor" "unknown block hash" normalConfig missingPredecessor,
      expectFailure "incorrect-tau" "tau order mismatch" normalConfig incorrectTau,
      expectFailure "incorrect-output-prefix" "output prefix hash mismatch" normalConfig incorrectOutput,
      expectFailure "wrong-weight-table" "weight table hash mismatch" normalConfig wrongWeightHash,
      expectFailure "low-stake-false-finality" "finality mismatch" lowConfig lowStakeFalseFinality
    ].mapM id
    pure (checks.all id)
  | .error reason, _, _ | _, .error reason, _ | _, _, .error reason =>
      IO.println s!"[negative/setup] FAIL: {reason}"
      pure false

-- Instantiate the reverse theorem on the wavelength-three example whose
-- two nonempty epochs retain the branch emitted before acknowledgement.
open TauEquivocationExample TauEquivocationExample.WavelengthThree in
example : CMRef.computeTau bonds validators afterAck afterAck_valid 3 selectLeader
    secondDomain toString 2 = .ok (leader6.id, secondOutput) :=
  computeTau_of_tauRef second_tau_output second_tau_plan

open TwoWaveExample in
/-- Exercise the formal output guard directly. A malformed Rust order would
instead be rejected later, during the independent hash comparison. -/
private def tauGuardTests : IO Bool := do
  let invalid := fun order =>
    match checkTauResult B2 (.ok (block1.id, order)) with
    | .error reason => reason == "tau output failed duplicate/predecessor validation"
    | .ok _ => false
  let empty := match tauRef bonds validators B0 B0_valid 1 selectLeader [] key 0 with
    | .ok [] => true
    | _ => false
  let propagated := match checkTauResult B2 (.error "plan failed") with
    | .error "plan failed" => true
    | _ => false
  let checks := [
    ("duplicate", invalid [block0.id, block0.id]),
    ("child-first", invalid [block1.id, block0.id]),
    ("empty-reference", empty),
    ("plan-error", propagated)]
  for (name, ok) in checks do
    IO.println s!"[tau/{name}] {if ok then "PASS ✓" else "FAIL"}"
  pure (checks.all Prod.snd)

/-- A two-epoch chain at wavelength one. Reverse lexical hash order forces
the parent edge, rather than the tie-break key, to determine the output. -/
private def tauReplayTests : IO Bool := do
  let config : ReplayConfig :=
    ⟨"fnv1a64-v1", "", 1, [⟨"01", 1⟩], [⟨0, "01"⟩, ⟨1, "01"⟩]⟩
  let config := { config with weightTableHash := computeWeightTableHash config }
  let inserts : List TraceEvent := [
    .insertBlock ⟨"01", some 0, some 0, "bb", [], [], "01", none⟩,
    .insertBlock ⟨"01", some 1, some 1, "aa", ["bb"], [], "01", none⟩]
  let run := fun leader order =>
    TraceEvent.runTauOrder ⟨"01", 1, 1, leader, order, 2⟩
  let trace := inserts ++ [run "aa" ["bb", "aa"],
    .emitOutput ⟨"01", 1, "bb", 0, computeOutputPrefixHash ["bb"]⟩,
    .emitOutput ⟨"01", 1, "aa", 1, computeOutputPrefixHash ["bb", "aa"]⟩]
  let state ← match validateConfig config >>= fun c => replayEvents c trace with
    | .error reason =>
      IO.println s!"[tau/two-epoch] FAIL: {reason}"
      return false
    | .ok state => pure state
  let ok := state.tauChecks == 1 && state.outputChecks == 2 && state.emitted == ["bb", "aa"]
  IO.println s!"[tau/two-epoch] {if ok then "PASS ✓" else "FAIL"}"
  let checks ← [
    expectFailure "tau-no-leader" "Lean found no finalized leader for tau" config
      [run "aa" ["bb", "aa"]],
    expectFailure "tau-wrong-leader" "tau leader mismatch" config
      (inserts ++ [run "bb" ["bb", "aa"]]),
    expectFailure "tau-duplicate" "tau order mismatch" config
      (inserts ++ [run "aa" ["bb", "bb"]]),
    expectFailure "tau-child-first" "tau order mismatch" config
      (inserts ++ [run "aa" ["aa", "bb"]])
  ].mapM id
  pure (ok && checks.all id)

def main : IO Unit := do
  let base := "traces"
  let parserOk ← parserTests base
  let negativeOk ← negativeTests base
  let guardOk ← tauGuardTests
  let tauOk ← tauReplayTests
  let delayedOk ← delayedNegativeTests base
  let visibleObservationOk ← visibleObservationNegativeTests base
  if parserOk && negativeOk && guardOk && tauOk && delayedOk && visibleObservationOk then
    IO.println "\n✓ Parser and replay conformance tests passed"
  else
    IO.println "\n✗ Parser or replay conformance test failed"
    IO.Process.exit 1
