/-
The block model: a single blocklace block and its well-formedness
conditions (author, parents, payload).

Mirrors the Rust types:
  - `BlockIdentity` → `BlockId`       (types/identity_id.rs)
  - `BlockContent`  → `BlockContent`  (types/content_id.rs)
  - `Block`         → `Block`         (block.rs)

The cryptographic hash is abstracted by an executable injective encoding.
Trace replay constructs formal content from the checked creator/predecessor
graph and a compact opaque payload tag, then records a separate one-to-one
association between the resulting `BlockId` and the concrete Rust digest. It
does not claim this natural-number encoding is the fixed-width Rust hash.

Owned by Issue 02 (KR1 — Blocklace Core).
-/

import Mathlib.Data.Finset.Basic
import Mathlib.Logic.Equiv.Finset

namespace CordialMiners

/-! ### Primitive identifiers -/

/-- Opaque node identifier — corresponds to `NodeId` in node_id.rs. -/
abbrev NodeId := Nat

/-- Opaque block identifier.
In Rust this is represented by `BlockIdentity`, which contains the
content hash, creator, and signature. At the Lean abstraction level,
we treat it as an opaque natural number.
-/
abbrev BlockId := Nat

/-! ### Block Content -/

/-- Block content `C = (v, P)`.

`payload` corresponds to the arbitrary value `v`, while `predecessors`
is the set `P` of predecessor block identities.
-/
structure BlockContent where
  payload      : List UInt8
  predecessors : Finset BlockId
  deriving DecidableEq

private def uint8Equiv : UInt8 ≃ Fin 256 where
  toFun value := ⟨value.toNat, value.toNat_lt⟩
  invFun value := UInt8.ofNat value.val
  left_inv value := UInt8.toNat_inj.mp (by simp)
  right_inv value := Fin.ext (by simp)

private instance : Encodable UInt8 :=
  Encodable.ofEquiv (Fin 256) uint8Equiv

private def blockContentEquiv : BlockContent ≃ List UInt8 × Finset BlockId where
  toFun content := (content.payload, content.predecessors)
  invFun data := { payload := data.1, predecessors := data.2 }
  left_inv _ := rfl
  right_inv _ := rfl

instance : Encodable BlockContent :=
  Encodable.ofEquiv (List UInt8 × Finset BlockId) blockContentEquiv

/-! ### Block Identity / Hash -/

-- Compact, injective, length-prefixed encoding for `BlockId`.
-- Concatenating bit-strings with self-delimiting binary length prefixes grows
-- linearly in total predecessor bits per round rather than squaring bit-length
-- at each nested `Nat.pair` (unlike `Encodable.encode`), keeping multi-round
-- DAG replay tractable.
private def natToBits : Nat → List Bool
  | 0 => []
  | n + 1 =>
      let m := n + 1
      (m % 2 == 1) :: natToBits (m / 2)
termination_by n => n

private def bitsToNat : List Bool → Nat
  | [] => 0
  | b :: bs => (if b then 1 else 0) + 2 * bitsToNat bs

private theorem bitsToNat_natToBits (n : Nat) : bitsToNat (natToBits n) = n := by
  induction n using Nat.strong_induction_on with
  | h n ih =>
    cases n with
    | zero => simp [natToBits, bitsToNat]
    | succ m =>
      have hlt : (m + 1) / 2 < m + 1 := Nat.div_lt_self (Nat.succ_pos m) (by decide)
      have hrec := ih ((m + 1) / 2) hlt
      simp only [natToBits, bitsToNat]
      rw [hrec]
      by_cases hodd : (m + 1) % 2 = 1 <;> simp [hodd] <;> omega

private theorem natToBits_inj {a b : Nat} (h : natToBits a = natToBits b) : a = b := by
  have := congrArg bitsToNat h
  simpa [bitsToNat_natToBits] using this

private def encodeHeader (len : Nat) : List Bool :=
  List.replicate len true ++ [false]

private theorem encodeHeader_prefix {k1 k2 : Nat} {s1 s2 : List Bool}
    (h : encodeHeader k1 ++ s1 = encodeHeader k2 ++ s2) : k1 = k2 ∧ s1 = s2 := by
  induction k1 generalizing k2 with
  | zero =>
    cases k2 with
    | zero =>
      simp [encodeHeader] at h
      exact ⟨rfl, h⟩
    | succ k2' =>
      simp [encodeHeader, List.replicate_succ] at h
  | succ k1' ih =>
    cases k2 with
    | zero =>
      simp [encodeHeader, List.replicate_succ] at h
    | succ k2' =>
      simp only [encodeHeader, List.replicate_succ, List.cons_append] at h
      have h' := (List.cons.inj h).2
      obtain ⟨hk, hs⟩ := ih (by simpa [encodeHeader] using h')
      exact ⟨congrArg Nat.succ hk, hs⟩

private def encodeNatBits (x : Nat) : List Bool :=
  let bs := natToBits x
  let len := natToBits bs.length
  encodeHeader len.length ++ len ++ bs

private theorem encodeNatBits_prefix {x y : Nat} {r1 r2 : List Bool}
    (h : encodeNatBits x ++ r1 = encodeNatBits y ++ r2) : x = y ∧ r1 = r2 := by
  unfold encodeNatBits at h
  simp only [List.append_assoc] at h
  obtain ⟨hlenLen, hrest1⟩ := encodeHeader_prefix h
  obtain ⟨hlenBits, hrest2⟩ := List.append_inj hrest1 hlenLen
  have hlenEq : (natToBits x).length = (natToBits y).length := natToBits_inj hlenBits
  obtain ⟨hbs, hr⟩ := List.append_inj hrest2 hlenEq
  exact ⟨natToBits_inj hbs, hr⟩

private def encodeNatListBits : List Nat → List Bool
  | [] => [false]
  | x :: xs => true :: encodeNatBits x ++ encodeNatListBits xs

private theorem encodeNatListBits_prefix {xs ys : List Nat} {r1 r2 : List Bool}
    (h : encodeNatListBits xs ++ r1 = encodeNatListBits ys ++ r2) : xs = ys ∧ r1 = r2 := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil =>
      simp [encodeNatListBits] at h
      exact ⟨rfl, h⟩
    | cons y ys' =>
      simp [encodeNatListBits] at h
  | cons x xs' ih =>
    cases ys with
    | nil =>
      simp [encodeNatListBits] at h
    | cons y ys' =>
      simp only [encodeNatListBits, List.cons_append, List.append_assoc] at h
      have h' := List.cons.inj h |>.2
      obtain ⟨hxy, hrest⟩ := encodeNatBits_prefix h'
      obtain ⟨hxs, hr⟩ := ih hrest
      exact ⟨congrArg₂ List.cons hxy hxs, hr⟩

private theorem bitsToNat_append_true_pos (bs : List Bool) :
    0 < bitsToNat (bs ++ [true]) := by
  induction bs with
  | nil => simp [bitsToNat]
  | cons b bs ih =>
    simp only [List.cons_append, bitsToNat]
    omega

private theorem bitsToNat_append_true_inj {bs cs : List Bool}
    (h : bitsToNat (bs ++ [true]) = bitsToNat (cs ++ [true])) : bs = cs := by
  induction bs generalizing cs with
  | nil =>
    cases cs with
    | nil => rfl
    | cons c cs' =>
      have hpos := bitsToNat_append_true_pos cs'
      simp only [List.nil_append, List.cons_append, bitsToNat] at h
      cases c <;> simp at h <;> omega
  | cons b bs' ih =>
    cases cs with
    | nil =>
      have hpos := bitsToNat_append_true_pos bs'
      simp only [List.nil_append, List.cons_append, bitsToNat] at h
      cases b <;> simp at h <;> omega
    | cons c cs' =>
      simp only [List.cons_append, bitsToNat] at h
      have hbc : b = c := by
        cases b <;> cases c <;> dsimp at h <;> first | rfl | omega
      subst hbc
      have htail : bitsToNat (bs' ++ [true]) = bitsToNat (cs' ++ [true]) := by
        cases b <;> dsimp at h <;> omega
      exact congrArg (List.cons _) (ih htail)

private def bitsToNatPrefix (bs : List Bool) : Nat :=
  bitsToNat (bs ++ [true])

/-- Executable injective abstraction of the signed content hash.

Corresponds to paper §2.2: i = signedhash((v, P), k_p).
The concrete Rust digest remains an external identifier in the trace adapter;
this encoding supplies the collision-free identifier used by the formal DAG.
-/
def hashContent (creator : NodeId) (content : BlockContent) : BlockId :=
  let payloadNats := content.payload.map UInt8.toNat
  let predNats := content.predecessors.sort (· ≤ ·)
  bitsToNatPrefix (encodeNatBits creator ++ encodeNatListBits payloadNats ++ encodeNatListBits predNats)

/--
Hash injectivity for the executable abstraction.
-/
theorem hashInj {n1 n2 : NodeId} {c1 c2 : BlockContent}
    (h : hashContent n1 c1 = hashContent n2 c2) : n1 = n2 ∧ c1 = c2 := by
  unfold hashContent bitsToNatPrefix at h
  have hbits := bitsToNat_append_true_inj h
  simp only [List.append_assoc] at hbits
  obtain ⟨hn, hrest1⟩ := encodeNatBits_prefix hbits
  obtain ⟨hp, hrest2⟩ := encodeNatListBits_prefix hrest1
  have hrest2' :
      encodeNatListBits (c1.predecessors.sort (· ≤ ·)) ++ [] =
      encodeNatListBits (c2.predecessors.sort (· ≤ ·)) ++ [] := by
    simpa using hrest2
  obtain ⟨hpreds, _⟩ := encodeNatListBits_prefix hrest2'
  have hpayload : c1.payload = c2.payload := by
    have hinj : Function.Injective UInt8.toNat := fun a b hab => UInt8.toNat_inj.mp hab
    exact List.map_injective_iff.mpr hinj hp
  have hpredFinset : c1.predecessors = c2.predecessors := by
    ext x
    rw [← Finset.mem_sort (r := (· ≤ ·)), hpreds, Finset.mem_sort]
  cases c1; cases c2
  simp only at hpayload hpredFinset
  subst hpayload; subst hpredFinset
  exact ⟨hn, rfl⟩

/-! ### Block -/

/--
A single blocklace block.

Every formal block identifier is the executable injective encoding of its
creator and content. The trace adapter separately retains the concrete Rust
digest and rejects duplicate digest declarations; the trace intentionally does
not expose enough bytes to reproduce Rust's cryptographic digest itself.
-/
structure Block where
  id        : BlockId
  creator   : NodeId
  content   : BlockContent
  id_eq     : id = hashContent creator content
  deriving DecidableEq

end CordialMiners
