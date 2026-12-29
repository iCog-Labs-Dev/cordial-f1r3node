/-
Correspondence between trace replay and the checked τ reference.
The two APIs share the epoch plan, but only replay requires a leader.
-/
import LeanVerification.OrderingProofs

namespace CordialMiners

open CMRef

section Correspondence

variable {bonds : NodeId → ℕ} {validators : Finset NodeId}
  {B : Blocklace} {hV : ValidBlocklace B}
  {wavelength : ℕ} {sel : ℕ → Option NodeId}
  {domain : List BlockId} {key : BlockId → String} {throughWave : ℕ}
  {leader : BlockId} {order : List BlockId} {epochs : List TauEpoch}

/-- Checking the flattened order covers edges and duplicates across epochs. -/
theorem tauRef_of_computeTau
    (hRun : computeTau bonds validators B hV wavelength sel domain key throughWave =
      .ok (leader, order))
    (hChecked : checkTopological (blockParents B) order order = true) :
    tauRef bonds validators B hV wavelength sel domain key throughWave = .ok order := by
  unfold computeTau at hRun
  cases hPlan : computeTauPlan bonds validators B hV wavelength sel domain key throughWave with
  | error reason =>
    rw [hPlan] at hRun
    contradiction
  | ok result =>
    rcases result with ⟨_ | latest, plan⟩
    · rw [hPlan] at hRun
      contradiction
    · rw [hPlan] at hRun
      change Except.ok (ε := String) (latest, flattenEpochs plan) = .ok (leader, order) at hRun
      cases hRun
      exact tauRef_eq_of_plan _ _ _ _ _ _ _ _ _ _ _ hPlan hChecked

/-- A successful reference result supplies replay's order. The shared plan
identifies the leader, which is absent from the reference return type. -/
theorem computeTau_of_tauRef
    (hRun : tauRef bonds validators B hV wavelength sel domain key throughWave = .ok order)
    (hPlan : computeTauPlan bonds validators B hV wavelength sel domain key throughWave =
      .ok (some leader, epochs)) :
    computeTau bonds validators B hV wavelength sel domain key throughWave =
      .ok (leader, order) := by
  unfold tauRef at hRun
  rw [hPlan] at hRun
  change (if checkTopological (blockParents B) (flattenEpochs epochs) (flattenEpochs epochs)
    then Except.ok (flattenEpochs epochs)
    else Except.error "tau output failed duplicate/predecessor validation") = _ at hRun
  split at hRun
  · cases hRun
    unfold computeTau
    rw [hPlan]
    rfl
  · contradiction

/-- A successful search with no leader differs from failure to build a plan. -/
theorem tau_no_finalized_leader
    (hPlan : computeTauPlan bonds validators B hV wavelength sel domain key throughWave =
      .ok (none, epochs)) :
    tauRef bonds validators B hV wavelength sel domain key throughWave = .ok [] ∧
    computeTau bonds validators B hV wavelength sel domain key throughWave =
      .error "Lean found no finalized leader for tau" := by
  have hEmpty := computeTauPlan_none_epochs _ _ _ _ _ _ _ _ _ _ hPlan
  subst epochs
  unfold tauRef computeTau
  rw [hPlan]
  exact ⟨rfl, rfl⟩

end Correspondence

/-- Validate the complete result once, preserving the selected leader and
propagating plan errors unchanged. -/
def checkTauResult (B : Blocklace) :
    Except String (BlockId × List BlockId) → Except String (BlockId × List BlockId)
  | .error reason => .error reason
  | .ok (leader, order) =>
    if checkTopological (blockParents B) order order then .ok (leader, order)
    else .error "tau output failed duplicate/predecessor validation"

theorem checkTauResult_ok_iff {B : Blocklace} {result : Except String (BlockId × List BlockId)}
    {leader : BlockId} {order : List BlockId} :
    checkTauResult B result = .ok (leader, order) ↔
      result = .ok (leader, order) ∧ checkTopological (blockParents B) order order = true := by
  cases result with
  | error => simp [checkTauResult]
  | ok pair =>
    rcases pair with ⟨l, xs⟩
    simp only [checkTauResult]
    split
    · constructor
      · intro h
        cases h
        exact ⟨rfl, by assumption⟩
      · exact And.left
    · constructor
      · intro h
        contradiction
      · rintro ⟨h, hc⟩
        cases h
        contradiction

end CordialMiners
