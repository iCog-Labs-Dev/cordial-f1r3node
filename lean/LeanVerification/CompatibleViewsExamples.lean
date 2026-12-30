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

This module defines the consensus parameters, the nine blocks, and the three
blocklaces built via `blocklaceInsert`, and proves `ValidBlocklace` for each.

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

end CordialMiners.CompatibleViewsExample
