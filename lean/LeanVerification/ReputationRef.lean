/-
Executable PoR stages for canonical u64 inputs. Nat lets us test intermediate
u128 bounds before narrowing. Every division below is unsigned floor division.
-/
import LeanVerification.SlashingRef

namespace CordialMiners.ReputationRef

inductive Policy where
  | reject | neutral | carryForward
  deriving DecidableEq

structure Config where
  scale : Nat
  initial : Nat
  alpha : Nat
  minimum : Nat
  maximum : Nat
  policy : Policy
  threshold : Nat
  basePenalty : Nat
  gamma : Nat

def Config.slashing (c : Config) : SlashingConfig :=
  ⟨c.scale, c.threshold, c.basePenalty, c.scale⟩

def validate (c : Config) : Except String Unit :=
  if c.scale = 0 ∨ c.alpha > c.scale ∨ c.initial > c.scale ∨ c.minimum > c.maximum ∨
      c.threshold > c.scale ∨ c.basePenalty > c.scale ∨ c.gamma > c.scale then
    .error "invalid_configuration"
  else .ok ()

/-- Structural checks from Rust's penalty_events_commitment, before ratings.
Membership, prior exclusion and participation require the later transition.
The fixture projection trusts byte-level commitments and authorization. -/
def validateEvents {context : PenaltyAuthorizationContext} (round : Nat)
    (events : PenaltyTransitionEvents context) : Except String Unit :=
  if events.round = round ∧ BoundedPenaltyEvidence events ∧
      (allPenaltyOffenders events).Nodup ∧
      (∀ e ∈ events.equivocations, e.applicationRound = round ∧ e.evidence ≠ []) ∧
      (∀ e ∈ events.inactivity, e.missedRounds = 1) then
    .ok ()
  else .error "invalid_penalty_events"

structure Rating where
  round : Nat
  rater : NodeId
  recipient : NodeId
  score : Nat
  signature : List Nat
  deriving DecidableEq, Repr

def Before (a b : Rating) : Prop :=
  a.recipient < b.recipient ∨ (a.recipient = b.recipient ∧ a.rater < b.rater)

instance (a b : Rating) : Decidable (Before a b) := by unfold Before; infer_instance

/-- Both Rust stages sort by recipient, then rater. A repeated key fails
even when scores or signatures differ. -/
def canonical (ratings : List Rating) (duplicate : String) : Except String (List Rating) :=
  let sorted := ratings.mergeSort fun a b => decide (¬ Before b a)
  if sorted.Pairwise Before then .ok sorted else .error duplicate

private def checkRatings (c : Config) (round : Nat) (ratings : List Rating) : Except String Unit := do
  for r in ratings do
    if r.round != round then throw "invalid_rating_round"
    if r.rater == r.recipient then throw "self_rating"
    if r.score < c.minimum then throw "rating_below_minimum"
    if r.score > c.maximum then throw "rating_above_maximum"
    if r.signature.isEmpty then throw "missing_rating_signature"

def batch (c : Config) (round : Nat) (ratings : List Rating) : Except String (List Rating) := do
  checkRatings c round ratings
  canonical ratings "duplicate_rating"

def matrix (round : Nat) (ratings : List Rating) : Except String (List Rating) :=
  if ratings.any (·.round != round) then .error "invalid_rating_round"
  else canonical ratings "duplicate_matrix_entry"

abbrev Values := List (NodeId × Nat)
abbrev Normalized := List (Rating × Nat)

/-- On a canonical matrix, each recipient occurs in one contiguous group. -/
def groups {α : Type} (recipient : α → NodeId) (rows : List α) : List (NodeId × List α) :=
  (rows.map recipient).eraseDups.map fun id => (id, rows.filter (fun r => recipient r == id))

def normalizedScore (s low high score : Nat) : Nat :=
  (score - low + s) * s / (high - low + s)

def normalize (s : Nat) (ratings : List Rating) : Except String Normalized := do
  if s = 0 then throw "invalid_normalization_scale"
  let chunks ← (groups Rating.recipient ratings).mapM fun (_, rows) => do
    let scores := rows.map Rating.score
    let low := scores.foldl min u64Max
    let high := scores.foldl max 0
    -- Rust tests the largest possible numerator before processing the group.
    if (high - low + s) * s > u128Max then throw "normalization_overflow"
    pure (rows.map fun r => (r, normalizedScore s low high r.score))
  pure chunks.flatten

def weightedSum (prev : PenaltyReputationState) : Normalized → Nat → Except String Nat
  | [], total => .ok total
  | (r, score) :: rows, total =>
    let next := total + score * (prev.account r.rater).activeReputation
    if r.rater ∉ prev.validatorIds then .error "missing_rater_reputation"
    else if next > u128Max then .error "liquid_rank_overflow"
    else weightedSum prev rows next

def contribution (s : Nat) (prev : PenaltyReputationState) (rows : Normalized) :
    Except String Nat := do
  let total ← weightedSum prev rows 0
  if total / s > u64Max then .error "liquid_rank_overflow" else .ok (total / s)

def liquidRank (s : Nat) (prev : PenaltyReputationState) (rows : Normalized) :
    Except String Values := do
  if s = 0 then throw "invalid_liquid_rank_scale"
  (groups (fun row => row.1.recipient) rows).mapM fun (id, group) => do
    pure (id, ← contribution s prev group)

def blendValue (s alpha fresh old : Nat) : Nat :=
  (alpha * fresh + (s - alpha) * old) / s

def blend (c : Config) (round : Nat) (prev : PenaltyReputationState) (rank : Values) :
    Except String Values := do
  if c.scale = 0 then throw "invalid_transition_scale"
  if c.alpha > c.scale then throw "invalid_liquid_rank_alpha"
  validate c
  if prev.round + 1 != round then throw "invalid_transition_round"
  let ids := (prev.validatorIds ++ rank.map Prod.fst).eraseDups.mergeSort
  ids.mapM fun id => do
    let old ← if id ∈ prev.validatorIds then pure (prev.account id).activeReputation
      else if c.policy = .reject then throw "missing_previous_reputation"
      else pure c.initial
    let fresh ← match rank.lookup id, c.policy with
      | some value, _ => pure value
      | none, .reject => throw "missing_contribution_entry"
      | none, .neutral => pure c.initial
      | none, .carryForward => pure old
    -- A convex combination of u64 values has a numerator at most scale * u64Max.
    pure (id, blendValue c.scale c.alpha fresh old)

/-- Rust's integer square root is floored *before* nearest-integer rounding. -/
def clampValue (s r : Nat) : Except String Nat :=
  let squares := s*s + r*r
  let d := Nat.sqrt squares
  let numerator := r*s + d/2
  if s = 0 then .error "invalid_clamp_scale"
  else if squares > u128Max ∨ d = 0 ∨ numerator > u128Max then .error "clamp_overflow"
  else .ok (min u64Max (numerator / d))

def clampEntry (c : Config) (prev : PenaltyReputationState) (rank : Values)
    (id : NodeId) (value : Nat) : Except String Nat :=
  if c.policy = .carryForward ∧ id ∈ prev.validatorIds ∧ rank.lookup id = none then
    .ok (prev.account id).activeReputation
  else clampValue c.scale value

def clamp (c : Config) (prev : PenaltyReputationState) (rank blended : Values) :
    Except String Values := do
  if c.scale = 0 then throw "invalid_clamp_scale"
  blended.mapM fun (id, value) => do pure (id, ← clampEntry c prev rank id value)

/-- Restore tombstones after clamping, even when an excluded key received ratings. -/
def candidate (round : Nat) (prev : PenaltyReputationState) (clamped : Values) :
    PenaltyReputationState :=
  ⟨round, clamped.map Prod.fst, fun id =>
    if id ∈ prev.validatorIds ∧ (prev.account id).excluded then
      ⟨0, (prev.account id).retainedReputation, true⟩
    else ⟨(clamped.lookup id).getD 0, 0, false⟩⟩

def authorizedWeights (state : PenaltyReputationState) (ids : List NodeId) :
    Except String Values :=
  let weights := SlashingRef.exportedWeights state ids.eraseDups.mergeSort
  let total := (weights.map Prod.snd).sum
  if ids = [] then .error "empty_authorized_validator_set"
  else if ¬ ids ⊆ state.validatorIds then .error "missing_authorized_validator_reputation"
  else if total > u128Max then .error "authorized_validator_weight_overflow"
  else if total = 0 then .error "zero_authorized_validator_weight"
  else .ok weights

/-! ## Stage contracts -/

/-- Each successful executable stage is single-valued.
This applies also to partially applied stages with fixed configuration/state. -/
theorem deterministic {α β ε : Type} (stage : α → Except ε β) (input : α)
    {x y : β} (hx : stage input = .ok x) (hy : stage input = .ok y) : x = y :=
  Except.ok.inj (hx.symm.trans hy)

theorem canonical_spec {xs ys : List Rating} {err : String}
    (h : canonical xs err = .ok ys) : ys.Pairwise Before ∧ ys.Perm xs := by
  simp only [canonical] at h
  split at h
  · cases h
    exact ⟨by assumption, List.mergeSort_perm _ _⟩
  · contradiction

/-- Successful sorting at either boundary is independent of arrival order. -/
theorem canonical_unique {xs ys a b : List Rating} {e f : String} (perm : xs.Perm ys)
    (ha : canonical xs e = .ok a) (hb : canonical ys f = .ok b) : a = b := by
  obtain ⟨pa, sa⟩ := canonical_spec ha
  obtain ⟨pb, sb⟩ := canonical_spec hb
  apply List.Perm.eq_of_pairwise _ pa pb (sa.trans (perm.trans sb.symm))
  intro x y _ _ hxy hyx
  simp only [Before, NodeId] at hxy hyx
  omega

theorem batch_canonical {c : Config} {round : Nat} {xs ys : List Rating}
    (h : batch c round xs = .ok ys) : canonical xs "duplicate_rating" = .ok ys := by
  cases hc : checkRatings c round xs <;> simp [batch, hc, Bind.bind, Except.bind] at h
  exact h

theorem matrix_spec {round : Nat} {xs ys : List Rating}
    (h : matrix round xs = .ok ys) :
    ys.Pairwise Before ∧ ys.Perm xs ∧ ∀ r ∈ ys, r.round = round := by
  unfold matrix at h
  split at h
  · contradiction
  rename_i hr
  obtain ⟨ordered, perm⟩ := canonical_spec h
  refine ⟨ordered, perm, fun r hm => ?_⟩
  simp at hr
  exact hr r (perm.mem_iff.mp hm)

theorem normalizedScore_bound {s low high score : Nat} (h : score ≤ high) :
    normalizedScore s low high score ≤ s := by
  apply Nat.div_le_of_le_mul
  exact Nat.mul_le_mul_right s (by omega)

theorem equal_scores {s score : Nat} (hs : 0 < s) :
    normalizedScore s score score score = s := by
  simp [normalizedScore, Nat.ne_of_gt hs]

theorem weightedSum_bound {prev : PenaltyReputationState} {rows : Normalized} {start total : Nat}
    (hs : start ≤ u128Max) (h : weightedSum prev rows start = .ok total) : total ≤ u128Max := by
  induction rows generalizing start with
  | nil => simp [weightedSum] at h; exact h ▸ hs
  | cons row rows ih =>
    rcases row with ⟨r, score⟩
    simp only [weightedSum] at h
    split_ifs at h
    exact ih (by omega) h

theorem contribution_bound {s result : Nat} {prev : PenaltyReputationState} {rows : Normalized}
    (h : contribution s prev rows = .ok result) :
    ∃ total, weightedSum prev rows 0 = .ok total ∧ total ≤ u128Max ∧
      result = total / s ∧ result ≤ u64Max := by
  cases ht : weightedSum prev rows 0 with
  | error e => simp [contribution, ht, Bind.bind, Except.bind] at h
  | ok total =>
    refine ⟨total, rfl, weightedSum_bound (by decide) ht, ?_⟩
    simp only [contribution, ht, Bind.bind, Except.bind] at h
    split at h
    · contradiction
    · cases h
      exact ⟨rfl, by omega⟩

theorem blend_numerator_bound {s alpha fresh old limit : Nat}
    (ha : alpha ≤ s) (hf : fresh ≤ limit) (ho : old ≤ limit) :
    alpha * fresh + (s - alpha) * old ≤ s * limit := by
  calc
    _ ≤ alpha * limit + (s - alpha) * limit :=
      Nat.add_le_add (Nat.mul_le_mul_left _ hf) (Nat.mul_le_mul_left _ ho)
    _ = _ := by rw [← Nat.add_mul, Nat.add_sub_of_le ha]

theorem blend_fits {s alpha fresh old : Nat} (hs : s ≤ u64Max)
    (ha : alpha ≤ s) (hf : fresh ≤ u64Max) (ho : old ≤ u64Max) :
    alpha * fresh + (s - alpha) * old ≤ u128Max ∧ blendValue s alpha fresh old ≤ u64Max := by
  have h := blend_numerator_bound ha hf ho
  exact ⟨h.trans ((Nat.mul_le_mul_right u64Max hs).trans (by decide)), Nat.div_le_of_le_mul h⟩

theorem clamp_bound {s r result : Nat} (h : clampValue s r = .ok result) :
    result ≤ s ∧ result ≤ u64Max := by
  unfold clampValue at h
  dsimp only at h
  split at h
  · contradiction
  split at h
  · contradiction
  rename_i ok
  cases h
  refine ⟨le_trans (min_le_right _ _) ?_, min_le_left _ _⟩
  have hr : r ≤ Nat.sqrt (s*s + r*r) := Nat.le_sqrt.mpr (Nat.le_add_left _ _)
  have hd : 0 < Nat.sqrt (s*s + r*r) := by omega
  apply (Nat.div_le_iff_le_mul hd).mpr
  have hmul := Nat.mul_le_mul_left s hr
  rw [Nat.mul_comm r s]
  omega

theorem carry_forward {c : Config} {prev : PenaltyReputationState} {rank : Values}
    {id value : Nat} (hp : c.policy = .carryForward) (hm : id ∈ prev.validatorIds)
    (hn : rank.lookup id = none) :
    clampEntry c prev rank id value = .ok (prev.account id).activeReputation := by
  simp [clampEntry, hp, hm, hn]

theorem candidate_excluded {prev : PenaltyReputationState} {id : NodeId}
    (round : Nat) (clamped : Values) (hm : id ∈ prev.validatorIds)
    (he : (prev.account id).excluded = true) :
    (candidate round prev clamped).account id = ⟨0, (prev.account id).retainedReputation, true⟩ := by
  simp [candidate, hm, he]

theorem authorized_spec {state : PenaltyReputationState} {ids : List NodeId} {out : Values}
    (h : authorizedWeights state ids = .ok out) :
    ids ⊆ state.validatorIds ∧ 0 < (out.map Prod.snd).sum ∧ (out.map Prod.snd).sum ≤ u128Max ∧
    ∀ id w, (id, w) ∈ out ↔ id ∈ ids ∧ w = exportedActiveWeight state id := by
  unfold authorizedWeights at h
  dsimp only at h
  split_ifs at h
  cases h
  refine ⟨by assumption, by omega, by omega, ?_⟩
  intro id w
  simp [SlashingRef.exportedWeights, eq_comm]

theorem authorized_ejected {state : PenaltyReputationState} {ids : List NodeId} {out : Values}
    (h : authorizedWeights state ids = .ok out) {id : NodeId} (hm : id ∈ ids)
    (he : (state.account id).excluded = true) : (id, 0) ∈ out :=
  ((authorized_spec h).2.2.2 id 0).mpr ⟨hm, (excluded_exportsZeroWeight state id he).symm⟩

end CordialMiners.ReputationRef
