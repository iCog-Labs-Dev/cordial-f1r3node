/-
Worked example for `same_wave_finality_agreement`: delayed delivery across
two distinct local validator views that embed into a common valid blocklace.

Setup:
- Validators `0, 1, 2, 3`, each with bond weight `1`.
- Wavelength `3`, wave `0`, leader is validator `0`.

| Block          | Creator    | Predecessors  |
|----------------|------------|---------------|
| `L`            | `0`        | none          |
| `a0,a1,a2,a3`  | `0,1,2,3`  | `L`           |
| `r0,r1,r2`     | `0,1,2`    | `a0, a1, a2`  |
| `r3`           | `3`        | `a1, a2, a3`  |

- View `B₁`: `L, a0, a1, a2, r0, r1, r2` (validator 3's blocks not yet delivered)
- View `B₂`: `L, a0, a1, a2, a3, r1, r2, r3` (`r0` not yet delivered)
- Common `B`: all nine blocks

This module builds the nine blocks and three valid blocklaces, shows that neither
view embeds into the other and that both embed into `B`, proves `L` final in each
view using different witnesses, and applies `same_wave_finality_agreement`.

Owned by Issue 04 (KR4 — Finalized Leader Safety) / Issue #333.
-/
import LeanVerification.CompatibleViews

namespace CordialMiners.CompatibleViewsExample

/-! ### Consensus parameters -/

/-- Four validators `0, 1, 2, 3`, each with bond weight `1`. -/
def bonds (node : NodeId) : ℕ :=
  if node < 4 then 1 else 0

/-- The validator set `{0, 1, 2, 3}`. -/
def validators : Finset NodeId := {0, 1, 2, 3}

/-- Wave length of `3` rounds (leader round, approval round, ratification round). -/
def wavelength : ℕ := 3

/-- The wave examined in this example. -/
def wave : ℕ := 0

/-- Leader selection: validator `0` leads every wave (in particular wave `0`). -/
def selectLeader (_w : ℕ) : Option NodeId := some 0

/-! ### Block definitions -/

/-- Helper to construct a block with empty payload and the given creator and predecessors. -/
def mkBlock (creator : NodeId) (preds : Finset BlockId) : Block :=
  let content : BlockContent := { payload := [], predecessors := preds }
  { id := hashContent creator content
    creator := creator
    content := content
    id_eq := rfl }

/-- Round 0 leader block by validator `0`. -/
def L : Block := mkBlock 0 ∅

/-- Round 1 approval blocks referencing `L`. -/
def a0 : Block := mkBlock 0 {L.id}
def a1 : Block := mkBlock 1 {L.id}
def a2 : Block := mkBlock 2 {L.id}
def a3 : Block := mkBlock 3 {L.id}

/-- Round 2 ratification blocks. -/
def r0 : Block := mkBlock 0 {a0.id, a1.id, a2.id}
def r1 : Block := mkBlock 1 {a0.id, a1.id, a2.id}
def r2 : Block := mkBlock 2 {a0.id, a1.id, a2.id}
def r3 : Block := mkBlock 3 {a1.id, a2.id, a3.id}

/-! ### Pairwise block distinctness -/

private theorem block_ne_of_creator_ne {b₁ b₂ : Block}
    (h : b₁.creator ≠ b₂.creator) : b₁.id ≠ b₂.id := by
  intro hid
  rw [b₁.id_eq, b₂.id_eq] at hid
  exact h (hashInj hid).1

private theorem block_ne_of_pred_mem_not_mem {b₁ b₂ : Block} {p : BlockId}
    (h₁ : p ∈ b₁.content.predecessors) (h₂ : p ∉ b₂.content.predecessors) :
    b₁.id ≠ b₂.id := by
  intro hid
  rw [b₁.id_eq, b₂.id_eq] at hid
  exact h₂ ((hashInj hid).2 ▸ h₁)

-- Distinctness within creator 0: L, a0, r0.
theorem a0_ne_L : a0.id ≠ L.id :=
  block_ne_of_pred_mem_not_mem (p := L.id) (by simp [a0, mkBlock]) (by simp [L, mkBlock])

theorem a1_ne_L : a1.id ≠ L.id := block_ne_of_creator_ne (by decide)
theorem a2_ne_L : a2.id ≠ L.id := block_ne_of_creator_ne (by decide)
theorem a3_ne_L : a3.id ≠ L.id := block_ne_of_creator_ne (by decide)

theorem r0_ne_L : r0.id ≠ L.id :=
  block_ne_of_pred_mem_not_mem (p := a1.id) (by simp [r0, mkBlock]) (by simp [L, mkBlock])

theorem r0_ne_a0 : r0.id ≠ a0.id :=
  block_ne_of_pred_mem_not_mem (p := a1.id) (by simp [r0, mkBlock])
    (by simp [a0, mkBlock, a1_ne_L])

-- Distinctness within creator 1: a1, r1.
theorem r1_ne_a1 : r1.id ≠ a1.id :=
  block_ne_of_pred_mem_not_mem (p := a0.id) (by simp [r1, mkBlock])
    (by simp [a1, mkBlock, a0_ne_L])

-- Distinctness within creator 2: a2, r2.
theorem r2_ne_a2 : r2.id ≠ a2.id :=
  block_ne_of_pred_mem_not_mem (p := a0.id) (by simp [r2, mkBlock])
    (by simp [a2, mkBlock, a0_ne_L])

-- Distinctness within creator 3: a3, r3.
theorem r3_ne_a3 : r3.id ≠ a3.id :=
  block_ne_of_pred_mem_not_mem (p := a1.id) (by simp [r3, mkBlock])
    (by simp [a3, mkBlock, a1_ne_L])

/-! ### Blocklace constructions -/

-- Shared prefix containing L, a0, a1, a2.
def B_L : Blocklace := blocklaceInsert emptyBlocklace L
def B_a0 : Blocklace := blocklaceInsert B_L a0
def B_a1 : Blocklace := blocklaceInsert B_a0 a1
def B_a2 : Blocklace := blocklaceInsert B_a1 a2

-- View B₁: L, a0, a1, a2, r0, r1, r2.
def B1_r0 : Blocklace := blocklaceInsert B_a2 r0
def B1_r1 : Blocklace := blocklaceInsert B1_r0 r1
def B₁ : Blocklace := blocklaceInsert B1_r1 r2

-- View B₂: L, a0, a1, a2, a3, r1, r2, r3.
def B2_a3 : Blocklace := blocklaceInsert B_a2 a3
def B2_r1 : Blocklace := blocklaceInsert B2_a3 r1
def B2_r2 : Blocklace := blocklaceInsert B2_r1 r2
def B₂ : Blocklace := blocklaceInsert B2_r2 r3

-- Common blocklace B: all nine blocks (B₁ extended with a3 and r3).
def B_a3 : Blocklace := blocklaceInsert B₁ a3
def B : Blocklace := blocklaceInsert B_a3 r3

/-! ### Membership helpers for validity proofs -/

private theorem L_mem_B_L : L.id ∈ B_L.keys := key_mem_insert_self emptyBlocklace L
private theorem L_mem_B_a0 : L.id ∈ B_a0.keys := key_mem_insert_of_mem B_L a0 L_mem_B_L
private theorem L_mem_B_a1 : L.id ∈ B_a1.keys := key_mem_insert_of_mem B_a0 a1 L_mem_B_a0
private theorem L_mem_B_a2 : L.id ∈ B_a2.keys := key_mem_insert_of_mem B_a1 a2 L_mem_B_a1

private theorem a0_mem_B_a2 : a0.id ∈ B_a2.keys :=
  key_mem_insert_of_mem B_a1 a2
    (key_mem_insert_of_mem B_a0 a1 (key_mem_insert_self B_L a0))

private theorem a1_mem_B_a2 : a1.id ∈ B_a2.keys :=
  key_mem_insert_of_mem B_a1 a2 (key_mem_insert_self B_a0 a1)

private theorem a2_mem_B_a2 : a2.id ∈ B_a2.keys :=
  key_mem_insert_self B_a1 a2

private theorem not_mem_B_a2_of_creator_ne {b : Block} (h1 : b.creator ≠ 0)
    (h2 : b.creator ≠ 1) (h3 : b.creator ≠ 2) : b.id ∉ B_a2.keys :=
  key_not_mem_insert B_a1 a2 (block_ne_of_creator_ne h3)
    (key_not_mem_insert B_a0 a1 (block_ne_of_creator_ne h2)
      (key_not_mem_insert B_L a0 (block_ne_of_creator_ne h1)
        (key_not_mem_insert emptyBlocklace L (block_ne_of_creator_ne h1)
          (no_mem_demoB0 b.id))))

/-! ### Validity proofs -/

theorem B_L_valid : ValidBlocklace B_L := by
  apply ValidBlocklace.insert emptyBlocklace L ValidBlocklace.empty
  · intro p hp; simp [L, mkBlock] at hp
  · exact no_mem_demoB0 L.id

theorem B_a0_valid : ValidBlocklace B_a0 := by
  apply ValidBlocklace.insert B_L a0 B_L_valid
  · intro p hp
    have : p = L.id := by simpa [a0, mkBlock] using hp
    exact this ▸ L_mem_B_L
  · exact key_not_mem_insert emptyBlocklace L a0_ne_L (no_mem_demoB0 a0.id)

theorem B_a1_valid : ValidBlocklace B_a1 := by
  apply ValidBlocklace.insert B_a0 a1 B_a0_valid
  · intro p hp
    have : p = L.id := by simpa [a1, mkBlock] using hp
    exact this ▸ L_mem_B_a0
  · exact key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert emptyBlocklace L a1_ne_L (no_mem_demoB0 a1.id))

theorem B_a2_valid : ValidBlocklace B_a2 := by
  apply ValidBlocklace.insert B_a1 a2 B_a1_valid
  · intro p hp
    have : p = L.id := by simpa [a2, mkBlock] using hp
    exact this ▸ L_mem_B_a1
  · exact key_not_mem_insert B_a0 a1 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert emptyBlocklace L a2_ne_L (no_mem_demoB0 a2.id)))

theorem B1_r0_valid : ValidBlocklace B1_r0 := by
  apply ValidBlocklace.insert B_a2 r0 B_a2_valid
  · intro p hp
    simp [r0, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact a0_mem_B_a2
    · exact a1_mem_B_a2
    · exact a2_mem_B_a2
  · exact key_not_mem_insert B_a1 a2 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_a0 a1 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_L a0 r0_ne_a0
          (key_not_mem_insert emptyBlocklace L r0_ne_L (no_mem_demoB0 r0.id))))

theorem B1_r1_valid : ValidBlocklace B1_r1 := by
  apply ValidBlocklace.insert B1_r0 r1 B1_r0_valid
  · intro p hp
    simp [r1, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B_a2 r0 a0_mem_B_a2
    · exact key_mem_insert_of_mem B_a2 r0 a1_mem_B_a2
    · exact key_mem_insert_of_mem B_a2 r0 a2_mem_B_a2
  · exact key_not_mem_insert B_a2 r0 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_a1 a2 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a0 a1 r1_ne_a1
          (key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
            (key_not_mem_insert emptyBlocklace L (block_ne_of_creator_ne (by decide))
              (no_mem_demoB0 r1.id)))))

/-- View `B₁` is a valid blocklace. -/
theorem B₁_valid : ValidBlocklace B₁ := by
  apply ValidBlocklace.insert B1_r1 r2 B1_r1_valid
  · intro p hp
    simp [r2, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B1_r0 r1 (key_mem_insert_of_mem B_a2 r0 a0_mem_B_a2)
    · exact key_mem_insert_of_mem B1_r0 r1 (key_mem_insert_of_mem B_a2 r0 a1_mem_B_a2)
    · exact key_mem_insert_of_mem B1_r0 r1 (key_mem_insert_of_mem B_a2 r0 a2_mem_B_a2)
  · exact key_not_mem_insert B1_r0 r1 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_a2 r0 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a1 a2 r2_ne_a2
          (key_not_mem_insert B_a0 a1 (block_ne_of_creator_ne (by decide))
            (key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
              (key_not_mem_insert emptyBlocklace L (block_ne_of_creator_ne (by decide))
                (no_mem_demoB0 r2.id))))))

theorem B2_a3_valid : ValidBlocklace B2_a3 := by
  apply ValidBlocklace.insert B_a2 a3 B_a2_valid
  · intro p hp
    have : p = L.id := by simpa [a3, mkBlock] using hp
    exact this ▸ L_mem_B_a2
  · exact not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide)

theorem B2_r1_valid : ValidBlocklace B2_r1 := by
  apply ValidBlocklace.insert B2_a3 r1 B2_a3_valid
  · intro p hp
    simp [r1, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B_a2 a3 a0_mem_B_a2
    · exact key_mem_insert_of_mem B_a2 a3 a1_mem_B_a2
    · exact key_mem_insert_of_mem B_a2 a3 a2_mem_B_a2
  · exact key_not_mem_insert B_a2 a3 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_a1 a2 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a0 a1 r1_ne_a1
          (key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
            (key_not_mem_insert emptyBlocklace L (block_ne_of_creator_ne (by decide))
              (no_mem_demoB0 r1.id)))))

theorem B2_r2_valid : ValidBlocklace B2_r2 := by
  apply ValidBlocklace.insert B2_r1 r2 B2_r1_valid
  · intro p hp
    simp [r2, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_of_mem B_a2 a3 a0_mem_B_a2)
    · exact key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_of_mem B_a2 a3 a1_mem_B_a2)
    · exact key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_of_mem B_a2 a3 a2_mem_B_a2)
  · exact key_not_mem_insert B2_a3 r1 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B_a2 a3 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a1 a2 r2_ne_a2
          (key_not_mem_insert B_a0 a1 (block_ne_of_creator_ne (by decide))
            (key_not_mem_insert B_L a0 (block_ne_of_creator_ne (by decide))
              (key_not_mem_insert emptyBlocklace L (block_ne_of_creator_ne (by decide))
                (no_mem_demoB0 r2.id))))))

/-- View `B₂` is a valid blocklace. -/
theorem B₂_valid : ValidBlocklace B₂ := by
  apply ValidBlocklace.insert B2_r2 r3 B2_r2_valid
  · intro p hp
    simp [r3, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B2_r1 r2
        (key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_of_mem B_a2 a3 a1_mem_B_a2))
    · exact key_mem_insert_of_mem B2_r1 r2
        (key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_of_mem B_a2 a3 a2_mem_B_a2))
    · exact key_mem_insert_of_mem B2_r1 r2
        (key_mem_insert_of_mem B2_a3 r1 (key_mem_insert_self B_a2 a3))
  · exact key_not_mem_insert B2_r1 r2 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B2_a3 r1 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a2 a3 r3_ne_a3
          (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide))))

theorem B_a3_valid : ValidBlocklace B_a3 := by
  apply ValidBlocklace.insert B₁ a3 B₁_valid
  · intro p hp
    have : p = L.id := by simpa [a3, mkBlock] using hp
    exact this ▸
      key_mem_insert_of_mem B1_r1 r2
        (key_mem_insert_of_mem B1_r0 r1
          (key_mem_insert_of_mem B_a2 r0 L_mem_B_a2))
  · exact key_not_mem_insert B1_r1 r2 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B1_r0 r1 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a2 r0 (block_ne_of_creator_ne (by decide))
          (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide))))

/-- Common blocklace `B` (all nine blocks) is a valid blocklace. -/
theorem B_valid : ValidBlocklace B := by
  apply ValidBlocklace.insert B_a3 r3 B_a3_valid
  · intro p hp
    simp [r3, mkBlock] at hp
    rcases hp with rfl | rfl | rfl
    · exact key_mem_insert_of_mem B₁ a3
        (key_mem_insert_of_mem B1_r1 r2
          (key_mem_insert_of_mem B1_r0 r1
            (key_mem_insert_of_mem B_a2 r0 a1_mem_B_a2)))
    · exact key_mem_insert_of_mem B₁ a3
        (key_mem_insert_of_mem B1_r1 r2
          (key_mem_insert_of_mem B1_r0 r1
            (key_mem_insert_of_mem B_a2 r0 a2_mem_B_a2)))
    · exact key_mem_insert_self B₁ a3
  · exact key_not_mem_insert B₁ a3 r3_ne_a3
      (key_not_mem_insert B1_r1 r2 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B1_r0 r1 (block_ne_of_creator_ne (by decide))
          (key_not_mem_insert B_a2 r0 (block_ne_of_creator_ne (by decide))
            (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide)))))

/-! ### Lookup helpers for `B₁`, `B₂`, and `B` -/

private theorem lookup_insert_self' (X : Blocklace) (blk : Block) :
    (blocklaceInsert X blk).lookup blk.id = some blk := by
  unfold blocklaceInsert
  exact Finmap.lookup_insert X

private theorem lookup_insert_ne' (X : Blocklace) (blk : Block) {x : BlockId}
    (hne : x ≠ blk.id) : (blocklaceInsert X blk).lookup x = X.lookup x := by
  unfold blocklaceInsert
  exact Finmap.lookup_insert_of_ne X hne

-- Helper to prove `X.lookup blk.id = none` from `blk.id ∉ X.keys`.
private theorem lookup_none_of_not_mem {X : Blocklace} {x : BlockId}
    (h : x ∉ X.keys) : X.lookup x = none := by
  cases hl : X.lookup x with
  | none => rfl
  | some blk => exact absurd (Finmap.mem_keys.mpr (Finmap.mem_iff.mpr ⟨blk, hl⟩)) h

-- Distinctness helpers between the remaining pairs needed for lookups.
private theorem r0_ne_r1 : r0.id ≠ r1.id := block_ne_of_creator_ne (by decide)
private theorem r0_ne_r2 : r0.id ≠ r2.id := block_ne_of_creator_ne (by decide)
private theorem r0_ne_r3 : r0.id ≠ r3.id := block_ne_of_creator_ne (by decide)
private theorem r0_ne_a1 : r0.id ≠ a1.id := block_ne_of_creator_ne (by decide)
private theorem r0_ne_a2 : r0.id ≠ a2.id := block_ne_of_creator_ne (by decide)
private theorem r0_ne_a3 : r0.id ≠ a3.id := block_ne_of_creator_ne (by decide)

private theorem a0_ne_a1 : a0.id ≠ a1.id := block_ne_of_creator_ne (by decide)
private theorem a0_ne_a2 : a0.id ≠ a2.id := block_ne_of_creator_ne (by decide)
private theorem a0_ne_a3 : a0.id ≠ a3.id := block_ne_of_creator_ne (by decide)
private theorem a0_ne_r1 : a0.id ≠ r1.id := block_ne_of_creator_ne (by decide)
private theorem a0_ne_r2 : a0.id ≠ r2.id := block_ne_of_creator_ne (by decide)
private theorem a0_ne_r3 : a0.id ≠ r3.id := block_ne_of_creator_ne (by decide)

private theorem a1_ne_a2 : a1.id ≠ a2.id := block_ne_of_creator_ne (by decide)
private theorem a1_ne_a3 : a1.id ≠ a3.id := block_ne_of_creator_ne (by decide)
private theorem a1_ne_r0 : a1.id ≠ r0.id := block_ne_of_creator_ne (by decide)
private theorem a1_ne_r2 : a1.id ≠ r2.id := block_ne_of_creator_ne (by decide)
private theorem a1_ne_r3 : a1.id ≠ r3.id := block_ne_of_creator_ne (by decide)

private theorem a2_ne_a3 : a2.id ≠ a3.id := block_ne_of_creator_ne (by decide)
private theorem a2_ne_r0 : a2.id ≠ r0.id := block_ne_of_creator_ne (by decide)
private theorem a2_ne_r1 : a2.id ≠ r1.id := block_ne_of_creator_ne (by decide)
private theorem a2_ne_r3 : a2.id ≠ r3.id := block_ne_of_creator_ne (by decide)

private theorem a3_ne_r0 : a3.id ≠ r0.id := block_ne_of_creator_ne (by decide)
private theorem a3_ne_r1 : a3.id ≠ r1.id := block_ne_of_creator_ne (by decide)
private theorem a3_ne_r2 : a3.id ≠ r2.id := block_ne_of_creator_ne (by decide)

private theorem r1_ne_r2 : r1.id ≠ r2.id := block_ne_of_creator_ne (by decide)
private theorem r1_ne_r3 : r1.id ≠ r3.id := block_ne_of_creator_ne (by decide)
private theorem r2_ne_r3 : r2.id ≠ r3.id := block_ne_of_creator_ne (by decide)

private theorem L_ne_r1 : L.id ≠ r1.id := block_ne_of_creator_ne (by decide)
private theorem L_ne_r2 : L.id ≠ r2.id := block_ne_of_creator_ne (by decide)
private theorem L_ne_r3 : L.id ≠ r3.id := block_ne_of_creator_ne (by decide)

-- Lookups in B₁.
private theorem B₁_lookup_L : B₁.lookup L.id = some L := by
  simp only [B₁, B1_r1, B1_r0, B_a2, B_a1, B_a0, B_L,
    lookup_insert_ne' _ _ L_ne_r2, lookup_insert_ne' _ _ L_ne_r1,
    lookup_insert_ne' _ _ r0_ne_L.symm, lookup_insert_ne' _ _ a2_ne_L.symm,
    lookup_insert_ne' _ _ a1_ne_L.symm, lookup_insert_ne' _ _ a0_ne_L.symm,
    lookup_insert_self']

private theorem B₁_lookup_a0 : B₁.lookup a0.id = some a0 := by
  simp only [B₁, B1_r1, B1_r0, B_a2, B_a1, B_a0,
    lookup_insert_ne' _ _ a0_ne_r2, lookup_insert_ne' _ _ a0_ne_r1,
    lookup_insert_ne' _ _ r0_ne_a0.symm, lookup_insert_ne' _ _ a0_ne_a2,
    lookup_insert_ne' _ _ a0_ne_a1, lookup_insert_self']

private theorem B₁_lookup_a1 : B₁.lookup a1.id = some a1 := by
  simp only [B₁, B1_r1, B1_r0, B_a2, B_a1,
    lookup_insert_ne' _ _ a1_ne_r2, lookup_insert_ne' _ _ r1_ne_a1.symm,
    lookup_insert_ne' _ _ a1_ne_r0, lookup_insert_ne' _ _ a1_ne_a2,
    lookup_insert_self']

private theorem B₁_lookup_a2 : B₁.lookup a2.id = some a2 := by
  simp only [B₁, B1_r1, B1_r0, B_a2,
    lookup_insert_ne' _ _ r2_ne_a2.symm, lookup_insert_ne' _ _ a2_ne_r1,
    lookup_insert_ne' _ _ a2_ne_r0, lookup_insert_self']

private theorem B₁_lookup_r0 : B₁.lookup r0.id = some r0 := by
  simp only [B₁, B1_r1, B1_r0,
    lookup_insert_ne' _ _ r0_ne_r2, lookup_insert_ne' _ _ r0_ne_r1,
    lookup_insert_self']

private theorem B₁_lookup_r1 : B₁.lookup r1.id = some r1 := by
  simp only [B₁, B1_r1, lookup_insert_ne' _ _ r1_ne_r2, lookup_insert_self']

private theorem B₁_lookup_r2 : B₁.lookup r2.id = some r2 := by
  simp only [B₁, lookup_insert_self']

private theorem B₁_lookup_a3 : B₁.lookup a3.id = none :=
  lookup_none_of_not_mem
    (key_not_mem_insert B1_r1 r2 a3_ne_r2
      (key_not_mem_insert B1_r0 r1 a3_ne_r1
        (key_not_mem_insert B_a2 r0 a3_ne_r0
          (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide)))))

-- Lookups in B₂.
private theorem B₂_lookup_L : B₂.lookup L.id = some L := by
  simp only [B₂, B2_r2, B2_r1, B2_a3, B_a2, B_a1, B_a0, B_L,
    lookup_insert_ne' _ _ L_ne_r3, lookup_insert_ne' _ _ L_ne_r2,
    lookup_insert_ne' _ _ L_ne_r1, lookup_insert_ne' _ _ a3_ne_L.symm,
    lookup_insert_ne' _ _ a2_ne_L.symm, lookup_insert_ne' _ _ a1_ne_L.symm,
    lookup_insert_ne' _ _ a0_ne_L.symm, lookup_insert_self']

private theorem B₂_lookup_a0 : B₂.lookup a0.id = some a0 := by
  simp only [B₂, B2_r2, B2_r1, B2_a3, B_a2, B_a1, B_a0,
    lookup_insert_ne' _ _ a0_ne_r3, lookup_insert_ne' _ _ a0_ne_r2,
    lookup_insert_ne' _ _ a0_ne_r1, lookup_insert_ne' _ _ a0_ne_a3,
    lookup_insert_ne' _ _ a0_ne_a2, lookup_insert_ne' _ _ a0_ne_a1,
    lookup_insert_self']

private theorem B₂_lookup_a1 : B₂.lookup a1.id = some a1 := by
  simp only [B₂, B2_r2, B2_r1, B2_a3, B_a2, B_a1,
    lookup_insert_ne' _ _ a1_ne_r3, lookup_insert_ne' _ _ a1_ne_r2,
    lookup_insert_ne' _ _ r1_ne_a1.symm, lookup_insert_ne' _ _ a1_ne_a3,
    lookup_insert_ne' _ _ a1_ne_a2, lookup_insert_self']

private theorem B₂_lookup_a2 : B₂.lookup a2.id = some a2 := by
  simp only [B₂, B2_r2, B2_r1, B2_a3, B_a2,
    lookup_insert_ne' _ _ a2_ne_r3, lookup_insert_ne' _ _ r2_ne_a2.symm,
    lookup_insert_ne' _ _ a2_ne_r1, lookup_insert_ne' _ _ a2_ne_a3,
    lookup_insert_self']

private theorem B₂_lookup_a3 : B₂.lookup a3.id = some a3 := by
  simp only [B₂, B2_r2, B2_r1, B2_a3,
    lookup_insert_ne' _ _ r3_ne_a3.symm, lookup_insert_ne' _ _ a3_ne_r2,
    lookup_insert_ne' _ _ a3_ne_r1, lookup_insert_self']

private theorem B₂_lookup_r1 : B₂.lookup r1.id = some r1 := by
  simp only [B₂, B2_r2, B2_r1,
    lookup_insert_ne' _ _ r1_ne_r3, lookup_insert_ne' _ _ r1_ne_r2,
    lookup_insert_self']

private theorem B₂_lookup_r2 : B₂.lookup r2.id = some r2 := by
  simp only [B₂, B2_r2, lookup_insert_ne' _ _ r2_ne_r3, lookup_insert_self']

private theorem B₂_lookup_r3 : B₂.lookup r3.id = some r3 := by
  simp only [B₂, lookup_insert_self']

private theorem B₂_lookup_r0 : B₂.lookup r0.id = none :=
  lookup_none_of_not_mem
    (key_not_mem_insert B2_r2 r3 r0_ne_r3
      (key_not_mem_insert B2_r1 r2 r0_ne_r2
        (key_not_mem_insert B2_a3 r1 r0_ne_r1
          (key_not_mem_insert B_a2 a3 r0_ne_a3
            (key_not_mem_insert B_a1 a2 r0_ne_a2
              (key_not_mem_insert B_a0 a1 r0_ne_a1
                (key_not_mem_insert B_L a0 r0_ne_a0
                  (key_not_mem_insert emptyBlocklace L r0_ne_L
                    (no_mem_demoB0 r0.id)))))))))

-- Sub-blocklace helper lemmas.
private theorem sub_insert_of_not_mem {X : Blocklace} {blk : Block}
    (hnew : blk.id ∉ X.keys) : SubBlocklace X (blocklaceInsert X blk) := by
  intro b b' hlookup
  have hne : b ≠ blk.id := by
    rintro rfl
    exact hnew (Finmap.mem_keys.mpr (Finmap.mem_iff.mpr ⟨b', hlookup⟩))
  exact (lookup_insert_ne' X blk hne).trans hlookup

private theorem sub_trans {X Y Z : Blocklace}
    (h₁ : SubBlocklace X Y) (h₂ : SubBlocklace Y Z) : SubBlocklace X Z :=
  fun b blk h => h₂ b blk (h₁ b blk h)

private theorem a3_not_mem_B₁ : a3.id ∉ B₁.keys :=
  key_not_mem_insert B1_r1 r2 a3_ne_r2
    (key_not_mem_insert B1_r0 r1 a3_ne_r1
      (key_not_mem_insert B_a2 r0 a3_ne_r0
        (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide))))

private theorem r3_not_mem_B_a3 : r3.id ∉ B_a3.keys :=
  key_not_mem_insert B₁ a3 r3_ne_a3
    (key_not_mem_insert B1_r1 r2 (block_ne_of_creator_ne (by decide))
      (key_not_mem_insert B1_r0 r1 (block_ne_of_creator_ne (by decide))
        (key_not_mem_insert B_a2 r0 (block_ne_of_creator_ne (by decide))
          (not_mem_B_a2_of_creator_ne (by decide) (by decide) (by decide)))))

/-! ### Step 3.1: The two views are incomparable -/

/-- `B₁` does not embed into `B₂` because `r0` is present only in `B₁`. -/
theorem B₁_not_sub_B₂ : ¬ SubBlocklace B₁ B₂ := by
  intro hsub
  have h := hsub r0.id r0 B₁_lookup_r0
  rw [B₂_lookup_r0] at h
  cases h

/-- `B₂` does not embed into `B₁` because `a3` is present only in `B₂`. -/
theorem B₂_not_sub_B₁ : ¬ SubBlocklace B₂ B₁ := by
  intro hsub
  have h := hsub a3.id a3 B₂_lookup_a3
  rw [B₁_lookup_a3] at h
  cases h

/-! ### Step 3.2: Both views embed into the common blocklace `B` -/

/-- View `B₁` embeds monotonically into `B`. -/
theorem B₁_sub_B : SubBlocklace B₁ B :=
  sub_trans (sub_insert_of_not_mem a3_not_mem_B₁) (sub_insert_of_not_mem r3_not_mem_B_a3)

-- Lookups in B (derived directly from `B₁_sub_B` and the last two insertions).
private theorem B_lookup_L : B.lookup L.id = some L := B₁_sub_B L.id L B₁_lookup_L
private theorem B_lookup_a0 : B.lookup a0.id = some a0 := B₁_sub_B a0.id a0 B₁_lookup_a0
private theorem B_lookup_a1 : B.lookup a1.id = some a1 := B₁_sub_B a1.id a1 B₁_lookup_a1
private theorem B_lookup_a2 : B.lookup a2.id = some a2 := B₁_sub_B a2.id a2 B₁_lookup_a2
private theorem B_lookup_r0 : B.lookup r0.id = some r0 := B₁_sub_B r0.id r0 B₁_lookup_r0
private theorem B_lookup_r1 : B.lookup r1.id = some r1 := B₁_sub_B r1.id r1 B₁_lookup_r1
private theorem B_lookup_r2 : B.lookup r2.id = some r2 := B₁_sub_B r2.id r2 B₁_lookup_r2
private theorem B_lookup_a3 : B.lookup a3.id = some a3 := by
  simp only [B, B_a3, lookup_insert_ne' _ _ r3_ne_a3.symm, lookup_insert_self']
private theorem B_lookup_r3 : B.lookup r3.id = some r3 := by
  simp only [B, lookup_insert_self']

/-- View `B₂` embeds monotonically into `B`. -/
theorem B₂_sub_B : SubBlocklace B₂ B := by
  intro x blk hlookup
  have hx : x ∈ B₂.keys := Finmap.mem_keys.mpr (Finmap.mem_iff.mpr ⟨blk, hlookup⟩)
  simp only [B₂, B2_r2, B2_r1, B2_a3, B_a2, B_a1, B_a0, B_L,
    blocklaceInsert, emptyBlocklace, Finmap.mem_keys, Finmap.mem_insert] at hx
  rcases hx with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | hfalse
  · rw [B₂_lookup_r3] at hlookup; cases hlookup; exact B_lookup_r3
  · rw [B₂_lookup_r2] at hlookup; cases hlookup; exact B_lookup_r2
  · rw [B₂_lookup_r1] at hlookup; cases hlookup; exact B_lookup_r1
  · rw [B₂_lookup_a3] at hlookup; cases hlookup; exact B_lookup_a3
  · rw [B₂_lookup_a2] at hlookup; cases hlookup; exact B_lookup_a2
  · rw [B₂_lookup_a1] at hlookup; cases hlookup; exact B_lookup_a1
  · rw [B₂_lookup_a0] at hlookup; cases hlookup; exact B_lookup_a0
  · rw [B₂_lookup_L] at hlookup; cases hlookup; exact B_lookup_L
  · exact absurd hfalse (by simp [Finmap.mem_def])

/-! ### Step 3.3: All four validators are honest in `B` and hold a strict 2/3 majority -/

/-- All four validators together hold weight `4`, satisfying `3 * 4 > 2 * 4`. -/
theorem validators_maj : StrictTwoThirdsMaj bonds validators validators := by
  unfold StrictTwoThirdsMaj bondOf validators bonds
  decide

private theorem creatorOf_of_lookup {X : Blocklace} {blk : Block}
    (hl : X.lookup blk.id = some blk) : creatorOf X blk.id = some blk.creator := by
  simp [creatorOf, hl]

private theorem B_keys_cases {x : BlockId} (hx : x ∈ B.keys) :
    x = L.id ∨ x = a0.id ∨ x = a1.id ∨ x = a2.id ∨ x = a3.id ∨
    x = r0.id ∨ x = r1.id ∨ x = r2.id ∨ x = r3.id := by
  simp [B, B_a3, B₁, B1_r1, B1_r0, B_a2, B_a1, B_a0, B_L,
    blocklaceInsert, emptyBlocklace, Finmap.mem_keys, Finmap.mem_insert] at hx
  tauto

-- Direct-step observation helper.
private theorem obs_step_of_lookup {X : Blocklace} {blk : Block} {p : BlockId}
    (hl : X.lookup blk.id = some blk) (hp : p ∈ blk.content.predecessors) :
    Observes X blk.id p :=
  observes_step X blk.id p ⟨blk, hl, hp⟩

/-- Every validator in `{0, 1, 2, 3}` is honest in `B`: each validator's blocks form a single chain. -/
theorem all_validators_honest : ∀ v ∈ validators, HonestIn B v := by
  intro v hv ⟨b₁, b₂, ⟨hmem₁, hmem₂, hcrEq, hne, hno₁₂, hno₂₁⟩, hcr₁⟩
  have hcr₂ : creatorOf B b₂ = some v := hcrEq.symm.trans hcr₁
  have obs_a0_L : Observes B a0.id L.id := obs_step_of_lookup B_lookup_a0 (by simp [a0, mkBlock])
  have obs_r0_a0 : Observes B r0.id a0.id := obs_step_of_lookup B_lookup_r0 (by simp [r0, mkBlock])
  have obs_r0_L : Observes B r0.id L.id := observes_trans B obs_r0_a0 obs_a0_L
  have obs_r1_a1 : Observes B r1.id a1.id := obs_step_of_lookup B_lookup_r1 (by simp [r1, mkBlock])
  have obs_r2_a2 : Observes B r2.id a2.id := obs_step_of_lookup B_lookup_r2 (by simp [r2, mkBlock])
  have obs_r3_a3 : Observes B r3.id a3.id := obs_step_of_lookup B_lookup_r3 (by simp [r3, mkBlock])
  have cL : creatorOf B L.id = some 0 := creatorOf_of_lookup B_lookup_L
  have ca0 : creatorOf B a0.id = some 0 := creatorOf_of_lookup B_lookup_a0
  have ca1 : creatorOf B a1.id = some 1 := creatorOf_of_lookup B_lookup_a1
  have ca2 : creatorOf B a2.id = some 2 := creatorOf_of_lookup B_lookup_a2
  have ca3 : creatorOf B a3.id = some 3 := creatorOf_of_lookup B_lookup_a3
  have cr0 : creatorOf B r0.id = some 0 := creatorOf_of_lookup B_lookup_r0
  have cr1 : creatorOf B r1.id = some 1 := creatorOf_of_lookup B_lookup_r1
  have cr2 : creatorOf B r2.id = some 2 := creatorOf_of_lookup B_lookup_r2
  have cr3 : creatorOf B r3.id = some 3 := creatorOf_of_lookup B_lookup_r3
  have hv_cases : v = 0 ∨ v = 1 ∨ v = 2 ∨ v = 3 := by simpa [validators] using hv
  rcases hv_cases with rfl | rfl | rfl | rfl <;>
  · rcases B_keys_cases hmem₁ with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    rcases B_keys_cases hmem₂ with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
    simp_all

/-! ### Depth, approval, and finality helpers -/

-- Compute depth of a block with empty predecessors.
private theorem depth_eq_zero_of_empty {X : Blocklace} (hV : ValidBlocklace X)
    {blk : Block} (hl : X.lookup blk.id = some blk)
    (hp : blk.content.predecessors = ∅) :
    blockDepth X hV blk.id = 0 := by
  unfold blockDepth
  rw [blockDepthWF_eq X (directPred_wf_of_valid X hV) blk.id, hl]
  simp [hp]

-- Compute depth of a block with a single predecessor of depth 0.
private theorem depth_eq_one_of_single {X : Blocklace} (hV : ValidBlocklace X)
    {blk : Block} {p : BlockId} (hl : X.lookup blk.id = some blk)
    (hp : blk.content.predecessors = {p}) (hdp : blockDepth X hV p = 0) :
    blockDepth X hV blk.id = 1 := by
  unfold blockDepth at hdp ⊢
  rw [blockDepthWF_eq X (directPred_wf_of_valid X hV) blk.id, hl]
  apply le_antisymm
  · apply Finset.sup_le
    intro ⟨q, hq⟩ _
    have : q = p := by simpa [hp] using hq
    dsimp only
    rw [this, hdp]
  · have hmem : p ∈ blk.content.predecessors := by simp [hp]
    have hle := Finset.le_sup
      (f := fun q : {x // x ∈ blk.content.predecessors} =>
        blockDepthWF X (directPred_wf_of_valid X hV) q.1 + 1)
      (Finset.mem_attach _ ⟨p, hmem⟩)
    dsimp only at hle
    rw [hdp] at hle
    exact hle

-- Compute depth of a block whose predecessors all have depth 1 (and at least one exists).
private theorem depth_eq_two_of_preds_one {X : Blocklace} (hV : ValidBlocklace X)
    {blk : Block} {p₀ : BlockId} (hl : X.lookup blk.id = some blk)
    (hp₀ : p₀ ∈ blk.content.predecessors)
    (hall : ∀ p ∈ blk.content.predecessors, blockDepth X hV p = 1) :
    blockDepth X hV blk.id = 2 := by
  unfold blockDepth at hall ⊢
  rw [blockDepthWF_eq X (directPred_wf_of_valid X hV) blk.id, hl]
  apply le_antisymm
  · apply Finset.sup_le
    intro ⟨q, hq⟩ _
    rw [hall q hq]
  · have hle := Finset.le_sup
      (f := fun q : {x // x ∈ blk.content.predecessors} =>
        blockDepthWF X (directPred_wf_of_valid X hV) q.1 + 1)
      (Finset.mem_attach _ ⟨p₀, hp₀⟩)
    rw [hall p₀ hp₀] at hle
    exact hle

-- If creator `v` is honest in `B` and `X` embeds into `B`, then creator `v` is honest in `X`.
private theorem honest_of_subBlocklace {X : Blocklace} (hV : ValidBlocklace X)
    (hsub : SubBlocklace X B) {v : NodeId} (hh : HonestIn B v) : HonestIn X v := by
  rintro ⟨b₁, b₂, ⟨hmem₁, hmem₂, hcrEq, hne, hno₁₂, hno₂₁⟩, hcr₁⟩
  have hmem₁B : b₁ ∈ B.keys := keys_mono hsub hmem₁
  have hmem₂B : b₂ ∈ B.keys := keys_mono hsub hmem₂
  have hcr₁B : creatorOf B b₁ = some v := (creatorOf_of_subBlocklace hsub hmem₁).symm.trans hcr₁
  have hcrEqB : creatorOf B b₁ = creatorOf B b₂ :=
    (creatorOf_of_subBlocklace hsub hmem₁).symm.trans
      (hcrEq.trans (creatorOf_of_subBlocklace hsub hmem₂))
  have hno₁₂B : ¬ Observes B b₁ b₂ :=
    fun h => hno₁₂ ((observes_iff_subBlocklace hV hsub hmem₁ hmem₂).mpr h)
  have hno₂₁B : ¬ Observes B b₂ b₁ :=
    fun h => hno₂₁ ((observes_iff_subBlocklace hV hsub hmem₂ hmem₁).mpr h)
  exact hh ⟨b₁, b₂, ⟨hmem₁B, hmem₂B, hcrEqB, hne, hno₁₂B, hno₂₁B⟩, hcr₁B⟩

-- An observation of a block created by an honest validator is always an approval.
private theorem approves_of_honest_creator {X : Blocklace} {a b : BlockId} {v : NodeId}
    (hb : b ∈ X.keys) (hcr : creatorOf X b = some v) (hh : HonestIn X v)
    (hobs : Observes X a b) : Approves X a b := by
  refine ⟨hobs, fun b' hcr' hne _ hinc => ?_⟩
  have hb'cr : creatorOf X b' = some v := hcr'.trans hcr
  have hb'mem : b' ∈ X.keys := by
    cases hl : X.lookup b' with
    | none => simp [creatorOf, hl] at hb'cr
    | some blk => exact Finmap.mem_keys.mpr (Finmap.mem_iff.mpr ⟨blk, hl⟩)
  exact hh ⟨b, b', ⟨hb, hb'mem, hcr'.symm, hne.symm, hinc.1, hinc.2⟩, hcr⟩

private theorem mem_of_lookup {X : Blocklace} {x : BlockId} {blk : Block}
    (hl : X.lookup x = some blk) : x ∈ X.keys :=
  Finmap.mem_keys.mpr (Finmap.mem_iff.mpr ⟨blk, hl⟩)

/-! ### Step 3.4: `L` is finalized for wave `0` in `B₁` (witness `{r0, r1, r2}`) -/

/-- `L` is a finalized leader for wave `0` in view `B₁`, using witness `{r0.id, r1.id, r2.id}`. -/
theorem L_final_B₁ :
    FinalLeader bonds validators B₁ B₁_valid wave wavelength selectLeader L.id := by
  have hL_mem : L.id ∈ B₁.keys := mem_of_lookup B₁_lookup_L
  have hL_cr : creatorOf B₁ L.id = some 0 := creatorOf_of_lookup B₁_lookup_L
  have hd_L : blockDepth B₁ B₁_valid L.id = 0 :=
    depth_eq_zero_of_empty B₁_valid B₁_lookup_L rfl
  have hd_a0 : blockDepth B₁ B₁_valid a0.id = 1 :=
    depth_eq_one_of_single B₁_valid B₁_lookup_a0 rfl hd_L
  have hd_a1 : blockDepth B₁ B₁_valid a1.id = 1 :=
    depth_eq_one_of_single B₁_valid B₁_lookup_a1 rfl hd_L
  have hd_a2 : blockDepth B₁ B₁_valid a2.id = 1 :=
    depth_eq_one_of_single B₁_valid B₁_lookup_a2 rfl hd_L
  have hd_r0 : blockDepth B₁ B₁_valid r0.id = 2 :=
    depth_eq_two_of_preds_one B₁_valid B₁_lookup_r0 (p₀ := a0.id) (by simp [r0, mkBlock])
      (by intro p hp; simp [r0, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hd_r1 : blockDepth B₁ B₁_valid r1.id = 2 :=
    depth_eq_two_of_preds_one B₁_valid B₁_lookup_r1 (p₀ := a0.id) (by simp [r1, mkBlock])
      (by intro p hp; simp [r1, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hd_r2 : blockDepth B₁ B₁_valid r2.id = 2 :=
    depth_eq_two_of_preds_one B₁_valid B₁_lookup_r2 (p₀ := a0.id) (by simp [r2, mkBlock])
      (by intro p hp; simp [r2, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hH0 : HonestIn B₁ 0 :=
    honest_of_subBlocklace B₁_valid B₁_sub_B (all_validators_honest 0 (by decide))
  have app_a0 : Approves B₁ a0.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₁_lookup_a0 (by simp [a0, mkBlock]))
  have app_a1 : Approves B₁ a1.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₁_lookup_a1 (by simp [a1, mkBlock]))
  have app_a2 : Approves B₁ a2.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₁_lookup_a2 (by simp [a2, mkBlock]))
  have hS_sub : ({0, 1, 2} : Finset NodeId) ⊆ validators := by decide
  have hS_maj : StrictTwoThirdsMaj bonds validators {0, 1, 2} := by
    unfold StrictTwoThirdsMaj bondOf validators bonds; decide
  have rat_of_preds : ∀ {r : Block}, B₁.lookup r.id = some r →
      r.content.predecessors = {a0.id, a1.id, a2.id} →
      Ratifies bonds validators B₁ r.id L.id := by
    intro r hlr hpr
    refine ⟨{0, 1, 2}, hS_sub, ?_, hS_maj⟩
    intro v hv
    have hv' : v = 0 ∨ v = 1 ∨ v = 2 := by simpa using hv
    rcases hv' with rfl | rfl | rfl
    · exact ⟨a0.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₁_lookup_a0, app_a0⟩
    · exact ⟨a1.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₁_lookup_a1, app_a1⟩
    · exact ⟨a2.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₁_lookup_a2, app_a2⟩
  refine ⟨⟨hL_mem, hL_cr, hd_L⟩, {r0.id, r1.id, r2.id}, ?_, ?_⟩
  · intro s hs
    simp only [Finset.mem_insert, Finset.mem_singleton] at hs
    rcases hs with rfl | rfl | rfl
    · exact ⟨mem_of_lookup B₁_lookup_r0, by simp [wave, wavelength, leaderRoundOfWave, hd_r0],
        by simp [wave, wavelength, lastRoundOfWave, hd_r0]⟩
    · exact ⟨mem_of_lookup B₁_lookup_r1, by simp [wave, wavelength, leaderRoundOfWave, hd_r1],
        by simp [wave, wavelength, lastRoundOfWave, hd_r1]⟩
    · exact ⟨mem_of_lookup B₁_lookup_r2, by simp [wave, wavelength, leaderRoundOfWave, hd_r2],
        by simp [wave, wavelength, lastRoundOfWave, hd_r2]⟩
  · refine ⟨{0, 1, 2}, hS_sub, ?_, hS_maj⟩
    intro v hv
    have hv' : v = 0 ∨ v = 1 ∨ v = 2 := by simpa using hv
    rcases hv' with rfl | rfl | rfl
    · exact ⟨r0.id, by simp, creatorOf_of_lookup B₁_lookup_r0, rat_of_preds B₁_lookup_r0 rfl⟩
    · exact ⟨r1.id, by simp, creatorOf_of_lookup B₁_lookup_r1, rat_of_preds B₁_lookup_r1 rfl⟩
    · exact ⟨r2.id, by simp, creatorOf_of_lookup B₁_lookup_r2, rat_of_preds B₁_lookup_r2 rfl⟩

/-! ### Step 3.5: `L` is finalized for wave `0` in `B₂` (witness `{r1, r2, r3}`) -/

/-- `L` is a finalized leader for wave `0` in view `B₂`, using witness `{r1.id, r2.id, r3.id}`. -/
theorem L_final_B₂ :
    FinalLeader bonds validators B₂ B₂_valid wave wavelength selectLeader L.id := by
  have hL_mem : L.id ∈ B₂.keys := mem_of_lookup B₂_lookup_L
  have hL_cr : creatorOf B₂ L.id = some 0 := creatorOf_of_lookup B₂_lookup_L
  have hd_L : blockDepth B₂ B₂_valid L.id = 0 :=
    depth_eq_zero_of_empty B₂_valid B₂_lookup_L rfl
  have hd_a0 : blockDepth B₂ B₂_valid a0.id = 1 :=
    depth_eq_one_of_single B₂_valid B₂_lookup_a0 rfl hd_L
  have hd_a1 : blockDepth B₂ B₂_valid a1.id = 1 :=
    depth_eq_one_of_single B₂_valid B₂_lookup_a1 rfl hd_L
  have hd_a2 : blockDepth B₂ B₂_valid a2.id = 1 :=
    depth_eq_one_of_single B₂_valid B₂_lookup_a2 rfl hd_L
  have hd_a3 : blockDepth B₂ B₂_valid a3.id = 1 :=
    depth_eq_one_of_single B₂_valid B₂_lookup_a3 rfl hd_L
  have hd_r1 : blockDepth B₂ B₂_valid r1.id = 2 :=
    depth_eq_two_of_preds_one B₂_valid B₂_lookup_r1 (p₀ := a0.id) (by simp [r1, mkBlock])
      (by intro p hp; simp [r1, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hd_r2 : blockDepth B₂ B₂_valid r2.id = 2 :=
    depth_eq_two_of_preds_one B₂_valid B₂_lookup_r2 (p₀ := a0.id) (by simp [r2, mkBlock])
      (by intro p hp; simp [r2, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hd_r3 : blockDepth B₂ B₂_valid r3.id = 2 :=
    depth_eq_two_of_preds_one B₂_valid B₂_lookup_r3 (p₀ := a1.id) (by simp [r3, mkBlock])
      (by intro p hp; simp [r3, mkBlock] at hp; rcases hp with rfl | rfl | rfl <;> assumption)
  have hH0 : HonestIn B₂ 0 :=
    honest_of_subBlocklace B₂_valid B₂_sub_B (all_validators_honest 0 (by decide))
  have app_a0 : Approves B₂ a0.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₂_lookup_a0 (by simp [a0, mkBlock]))
  have app_a1 : Approves B₂ a1.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₂_lookup_a1 (by simp [a1, mkBlock]))
  have app_a2 : Approves B₂ a2.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₂_lookup_a2 (by simp [a2, mkBlock]))
  have app_a3 : Approves B₂ a3.id L.id :=
    approves_of_honest_creator hL_mem hL_cr hH0 (obs_step_of_lookup B₂_lookup_a3 (by simp [a3, mkBlock]))
  have h012_sub : ({0, 1, 2} : Finset NodeId) ⊆ validators := by decide
  have h012_maj : StrictTwoThirdsMaj bonds validators {0, 1, 2} := by
    unfold StrictTwoThirdsMaj bondOf validators bonds; decide
  have h123_sub : ({1, 2, 3} : Finset NodeId) ⊆ validators := by decide
  have h123_maj : StrictTwoThirdsMaj bonds validators {1, 2, 3} := by
    unfold StrictTwoThirdsMaj bondOf validators bonds; decide
  have rat_012 : ∀ {r : Block}, B₂.lookup r.id = some r →
      r.content.predecessors = {a0.id, a1.id, a2.id} →
      Ratifies bonds validators B₂ r.id L.id := by
    intro r hlr hpr
    refine ⟨{0, 1, 2}, h012_sub, ?_, h012_maj⟩
    intro v hv
    have hv' : v = 0 ∨ v = 1 ∨ v = 2 := by simpa using hv
    rcases hv' with rfl | rfl | rfl
    · exact ⟨a0.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₂_lookup_a0, app_a0⟩
    · exact ⟨a1.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₂_lookup_a1, app_a1⟩
    · exact ⟨a2.id, obs_step_of_lookup hlr (by simp [hpr]), creatorOf_of_lookup B₂_lookup_a2, app_a2⟩
  have rat_r3 : Ratifies bonds validators B₂ r3.id L.id := by
    refine ⟨{1, 2, 3}, h123_sub, ?_, h123_maj⟩
    intro v hv
    have hv' : v = 1 ∨ v = 2 ∨ v = 3 := by simpa using hv
    rcases hv' with rfl | rfl | rfl
    · exact ⟨a1.id, obs_step_of_lookup B₂_lookup_r3 (by simp [r3, mkBlock]), creatorOf_of_lookup B₂_lookup_a1, app_a1⟩
    · exact ⟨a2.id, obs_step_of_lookup B₂_lookup_r3 (by simp [r3, mkBlock]), creatorOf_of_lookup B₂_lookup_a2, app_a2⟩
    · exact ⟨a3.id, obs_step_of_lookup B₂_lookup_r3 (by simp [r3, mkBlock]), creatorOf_of_lookup B₂_lookup_a3, app_a3⟩
  refine ⟨⟨hL_mem, hL_cr, hd_L⟩, {r1.id, r2.id, r3.id}, ?_, ?_⟩
  · intro s hs
    simp only [Finset.mem_insert, Finset.mem_singleton] at hs
    rcases hs with rfl | rfl | rfl
    · exact ⟨mem_of_lookup B₂_lookup_r1, by simp [wave, wavelength, leaderRoundOfWave, hd_r1],
        by simp [wave, wavelength, lastRoundOfWave, hd_r1]⟩
    · exact ⟨mem_of_lookup B₂_lookup_r2, by simp [wave, wavelength, leaderRoundOfWave, hd_r2],
        by simp [wave, wavelength, lastRoundOfWave, hd_r2]⟩
    · exact ⟨mem_of_lookup B₂_lookup_r3, by simp [wave, wavelength, leaderRoundOfWave, hd_r3],
        by simp [wave, wavelength, lastRoundOfWave, hd_r3]⟩
  · refine ⟨{1, 2, 3}, h123_sub, ?_, h123_maj⟩
    intro v hv
    have hv' : v = 1 ∨ v = 2 ∨ v = 3 := by simpa using hv
    rcases hv' with rfl | rfl | rfl
    · exact ⟨r1.id, by simp, creatorOf_of_lookup B₂_lookup_r1, rat_012 B₂_lookup_r1 rfl⟩
    · exact ⟨r2.id, by simp, creatorOf_of_lookup B₂_lookup_r2, rat_012 B₂_lookup_r2 rfl⟩
    · exact ⟨r3.id, by simp, creatorOf_of_lookup B₂_lookup_r3, rat_r3⟩

/-! ### Step 3.6: Exercise `same_wave_finality_agreement` -/

/-- Any block finalized for wave `0` in `B₁` and any block finalized for wave `0`
in `B₂` (under the shared parameters) must be equal, by `same_wave_finality_agreement`. -/
theorem views_agree (b₁ b₂ : BlockId)
    (hb₁ : FinalLeader bonds validators B₁ B₁_valid wave wavelength selectLeader b₁)
    (hb₂ : FinalLeader bonds validators B₂ B₂_valid wave wavelength selectLeader b₂) :
    b₁ = b₂ :=
  same_wave_finality_agreement bonds validators B₁ B₂ B
    B₁_valid B₂_valid B_valid B₁_sub_B B₂_sub_B
    wave wavelength (by decide) selectLeader
    validators (Finset.Subset.refl _) validators_maj all_validators_honest
    b₁ b₂ hb₁ hb₂

/-- Any block finalized for wave `0` in `B₂` must equal `L.id`, using `views_agree`
and `L_final_B₁`. -/
theorem final_in_B₂_eq_L (b : BlockId)
    (hb : FinalLeader bonds validators B₂ B₂_valid wave wavelength selectLeader b) :
    b = L.id :=
  (views_agree L.id b L_final_B₁ hb).symm

end CordialMiners.CompatibleViewsExample
