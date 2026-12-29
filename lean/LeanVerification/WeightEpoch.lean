/- One future PoR weight transition over a retained, unpruned blocklace. -/
import LeanVerification.Ordering

namespace CordialMiners.WeightEpoch

open CMRef

/-- Canonical full table identity. Zero alone does not imply permanent ejection.
The separate ejection list is evidence from the PoR state. -/
structure Snapshot where
  rows : List (NodeId × Nat)
  ejected : List NodeId
  deriving DecidableEq, Repr

def Snapshot.nodes (s : Snapshot) := s.rows.map Prod.fst

def Snapshot.bonds (s : Snapshot) (v : NodeId) : Nat :=
  (s.rows.lookup v).getD 0

def Snapshot.valid (s : Snapshot) : Bool :=
  decide (s.nodes.Pairwise (· < ·)) &&
  s.rows.any (fun p => p.2 > 0) && s.rows.all (fun p => p.2 < 2^64) &&
  decide (s.ejected.Pairwise (· < ·)) &&
  s.ejected.all (fun v => s.nodes.contains v && s.bonds v == 0)

structure Boundary where
  old : Snapshot
  next : Snapshot
  effective : Nat
  leader : BlockId
  sealedOrder : List BlockId
  deriving DecidableEq, Repr

def Boundary.compatible (b : Boundary) : Bool :=
  b.old.valid && b.next.valid && b.old.nodes == b.next.nodes &&
  b.old.ejected.all (fun v => b.next.ejected.contains v)

def Boundary.snapshot (b : Boundary) (wave : Nat) : Snapshot :=
  if wave < b.effective then b.old else b.next

/-- The same leader schedule and canonical block keys apply on both sides. -/
structure View where
  B : Blocklace
  valid : ValidBlocklace B
  domain : List BlockId
  key : BlockId → String
  wavelength : Nat
  select : Nat → Option NodeId

def View.wave (v : View) (id : BlockId) :=
  waveOfRound (blockDepth v.B v.valid id) v.wavelength

def View.finalAt (v : View) (s : Snapshot) (wave : Nat) :=
  finalLeaderAt? s.bonds s.nodes.toFinset v.B v.valid v.wavelength v.select v.domain wave

def decision (v : View) (b : Boundary) (wave : Nat) :=
  v.finalAt (b.snapshot wave) wave

inductive Error where
  | invalidSnapshot | validatorSetMismatch | invalidBoundary | boundaryNotFinal
  | prefixMismatch | leaderOutsideBoundary | ordering | conflictingRecord
  deriving DecidableEq, Repr

structure Output where
  anchor : BlockId
  blocks : List BlockId
  deriving DecidableEq, Repr

/-- Recompute the old τ at the named leader, even if a later leader now exists. -/
def history (v : View) (b : Boundary) : Except Error (List BlockId) :=
  let wave := v.wave b.leader
  match tauPlanFromLeader b.old.bonds b.old.nodes.toFinset v.B v.valid
      v.wavelength v.select v.domain v.key (wave + 1) wave b.leader with
  | .error _ => .error .ordering
  | .ok plan => .ok (flattenEpochs plan)

def validate (v : View) (b : Boundary) : Except Error Unit :=
  if b.old.nodes ≠ b.next.nodes then .error .validatorSetMismatch
  else if ¬ b.compatible then .error .invalidSnapshot
  else if v.wavelength = 0 ∨ b.leader ∉ v.domain ∨ b.effective ≤ v.wave b.leader then
    .error .invalidBoundary
  else if v.finalAt b.old (v.wave b.leader) ≠ some b.leader then .error .boundaryNotFinal
  else match history v b with
    | .error err => .error err
    | .ok blocks => if blocks = b.sealedOrder then .ok () else .error .prefixMismatch

/-- A descending scan restricted to eligible waves. The predicate is used
for the recursive ratification test, never for the head. -/
def latest (v : View) (b : Boundary) (limit : Nat) (accept : BlockId → Bool) :=
  (List.range limit).reverse.findSome? fun wave => do
    guard (wave ≥ b.effective)
    let id ← decision v b wave
    guard (accept id)
    some (wave, id)

def head? (v : View) (b : Boundary) :=
  latest v b ((v.domain.map v.wave).max?.getD 0 + 1) (fun _ => true)

def previous (v : View) (b : Boundary) (wave : Nat) (id : BlockId) :=
  latest v b wave (checkRatifies b.next.bonds b.next.nodes.toFinset v.B v.valid id)

/-- Check ancestry at *every* recursively selected leader. As in Rust,
remove previously emitted blocks before sorting the fresh approved set. -/
def extend (v : View) (b : Boundary) : Nat → Nat → BlockId → Except Error (List BlockId)
  | 0, _, _ => .error .ordering
  | fuel + 1, wave, id =>
    if wave < b.effective || id == b.leader || !checkObserves v.B v.valid id b.leader then
      .error .leaderOutsideBoundary
    else
      let prior : Except Error (List BlockId) := match previous v b wave id with
        | none => .ok b.sealedOrder
        | some (w, p) => extend v b fuel w p
      match prior with
      | .error err => .error err
      | .ok emitted =>
        let fresh := v.domain.filter fun block =>
          checkApproves v.B v.valid id block && !emitted.contains block
        match xsortRef (blockParents v.B) v.key fresh with
        | .error _ => .error .ordering
        | .ok suffix => .ok (emitted ++ suffix)

def replay (v : View) (b : Boundary) : Except Error Output :=
  match validate v b with
  | .error err => .error err
  | .ok () =>
    match head? v b with
    | none => .ok ⟨b.leader, b.sealedOrder⟩
    | some (wave, id) =>
      match extend v b (wave + 1) wave id with
      | .error err => .error err
      | .ok blocks => .ok ⟨id, blocks⟩

/-- Recovery checks the complete expected record and the adapter's stricter
adjacency rule. The caller supplies the authenticated checkpoint projection. -/
def recover (v : View) (expected stored : Boundary) : Except Error Output :=
  if stored ≠ expected then .error .conflictingRecord
  else if stored.effective ≠ v.wave stored.leader + 1 then .error .invalidBoundary
  else replay v stored

theorem decision_before (v : View) (b : Boundary) {w : Nat} (h : w < b.effective) :
    decision v b w = v.finalAt b.old w := by
  simp [decision, Boundary.snapshot, h]

theorem decision_from (v : View) (b : Boundary) {w : Nat} (h : b.effective ≤ w) :
    decision v b w = v.finalAt b.next w := by
  simp [decision, Boundary.snapshot, Nat.not_lt.mpr h]

theorem decision_activation (v : View) (b : Boundary) :
    decision v b b.effective = v.finalAt b.next b.effective :=
  decision_from v b le_rfl

theorem validated_history {v : View} {b : Boundary} (h : validate v b = .ok ()) :
    b.compatible ∧ v.wave b.leader < b.effective ∧
    decision v b (v.wave b.leader) = some b.leader ∧ history v b = .ok b.sealedOrder := by
  unfold validate at h
  split at h <;> try contradiction
  split at h <;> try contradiction
  rename_i hc
  split at h <;> try contradiction
  rename_i hw
  have earlier : v.wave b.leader < b.effective := Nat.lt_of_not_ge (fun he => hw (.inr (.inr he)))
  split at h <;> try contradiction
  rename_i hf
  refine ⟨by simpa using hc, earlier, (decision_before v b earlier).trans (not_not.mp hf), ?_⟩
  split at h <;> try contradiction
  split at h <;> try contradiction
  subst_vars
  assumption

theorem extend_ancestry {v : View} {b : Boundary} {fuel wave id : Nat} {blocks : List BlockId}
    (hb : b.leader ∈ v.B.keys) (h : extend v b fuel wave id = .ok blocks) :
    b.effective ≤ wave ∧ id ≠ b.leader ∧ Observes v.B id b.leader := by
  cases fuel with
  | zero => simp [extend] at h
  | succ fuel =>
    rw [extend] at h
    split at h <;> try contradiction
    rename_i hg
    simpa [checkObserves_iff v.B v.valid id b.leader hb, and_assoc] using hg

theorem extend_prefix (v : View) (b : Boundary) (fuel wave id : Nat) (blocks : List BlockId)
    (h : extend v b fuel wave id = .ok blocks) : b.sealedOrder <+: blocks := by
  induction fuel generalizing wave id blocks with
  | zero => simp [extend] at h
  | succ fuel ih =>
    rw [extend] at h
    split at h <;> try contradiction
    split at h
    · simp only at h
      split at h <;> try contradiction
      rw [← Except.ok.inj h]
      exact List.prefix_append _ _
    · simp only at h
      split at h <;> try contradiction
      rename_i emitted hPrior
      have hp := ih _ _ emitted hPrior
      split at h <;> try contradiction
      rw [← Except.ok.inj h]
      exact hp.trans (List.prefix_append _ _)

/-- Success entails revalidation of the old τ and preservation of that
exact sequence. Ancestry failures are errors, including on recursive calls. -/
theorem replay_prefix {v : View} {b : Boundary} {out : Output} (h : replay v b = .ok out) :
    history v b = .ok b.sealedOrder ∧ b.sealedOrder <+: out.blocks := by
  unfold replay at h
  split at h <;> try contradiction
  rename_i hv
  refine ⟨(validated_history hv).2.2.2, ?_⟩
  split at h
  · rw [← Except.ok.inj h]
  · split at h <;> try contradiction
    rw [← Except.ok.inj h]
    exact extend_prefix _ _ _ _ _ _ (by assumption)

theorem no_eligible_leader {v : View} {b : Boundary}
    (hv : validate v b = .ok ()) (hn : head? v b = none) :
    replay v b = .ok ⟨b.leader, b.sealedOrder⟩ := by
  simp [replay, hv, hn]

theorem recover_same (v : View) (b : Boundary)
    (h : b.effective = v.wave b.leader + 1) : recover v b b = replay v b := by
  simp [recover, h]

theorem recover_conflict (v : View) {expected stored : Boundary} (h : stored ≠ expected) :
    recover v expected stored = .error .conflictingRecord := by
  simp [recover, h]

theorem recovered_epoch {v : View} {b stored : Boundary} {out : Output}
    (h : recover v b stored = .ok out) :
    stored = b ∧ b.compatible ∧ replay v b = .ok out ∧ b.sealedOrder <+: out.blocks := by
  unfold recover at h
  split at h <;> try contradiction
  rename_i heq
  have eq := not_not.mp heq
  subst stored
  split at h <;> try contradiction
  refine ⟨rfl, ?_, h, (replay_prefix h).2⟩
  unfold replay at h
  split at h <;> try contradiction
  exact (validated_history (by assumption : validate v b = .ok ())).1

/-- A zero-weight member cannot change any certificate numerator. -/
theorem ejected_zero {s : Snapshot} (hs : s.valid) {n : NodeId} (hn : n ∈ s.ejected)
    (votes : Finset NodeId) :
    n ∈ s.nodes ∧ s.bonds n = 0 ∧ bondOf s.bonds (insert n votes) = bondOf s.bonds votes := by
  simp only [Snapshot.valid, Bool.and_eq_true, List.all_eq_true] at hs
  have he := hs.2 n hn
  simp at he
  refine ⟨he.1, he.2, ?_⟩
  by_cases h : n ∈ votes
  · rw [Finset.insert_eq_of_mem h]
  · simp [bondOf, Finset.sum_insert h, he.2]

theorem recovered_ejection {v : View} {b stored : Boundary} {out : Output}
    (h : recover v b stored = .ok out) {n : NodeId} (hn : n ∈ b.next.ejected)
    {w : Nat} (hw : b.effective ≤ w) (votes : Finset NodeId) :
    let s := stored.snapshot w
    s.nodes = b.old.nodes ∧ n ∈ s.nodes ∧ s.bonds n = 0 ∧
    bondOf s.bonds (insert n votes) = bondOf s.bonds votes := by
  obtain ⟨rfl, hc, _⟩ := recovered_epoch h
  simp only [Boundary.compatible, Bool.and_eq_true, beq_iff_eq] at hc
  simp only [Boundary.snapshot, if_neg (Nat.not_lt.mpr hw)]
  exact ⟨hc.1.2.symm, ejected_zero hc.1.1.2 hn votes⟩

end CordialMiners.WeightEpoch
