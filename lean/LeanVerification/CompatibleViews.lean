/-
Same-wave finality agreement across compatible validator views.

If two valid local blocklaces `B₁` and `B₂` both embed monotonically into a
common valid blocklace `B` (`SubBlocklace B₁ B` and `SubBlocklace B₂ B`),
and a strict two-thirds bond supermajority of `validators` remains honest in
`B`, then any two blocks finalized for the same wave in `B₁` and `B₂` under
the same consensus parameters must be equal.

The proof lifts both finality witnesses into `B` with
`FinalLeader_of_subBlocklace` and applies `no_conflicting_finals` in `B`.

Owned by Issue 04 (KR4 — Finalized Leader Safety) / Issue #333.
-/
import LeanVerification.Ordering

namespace CordialMiners

/-- **Same-wave finality agreement across compatible views.**

Given two valid blocklaces `B₁` and `B₂` that embed via `SubBlocklace` into a
common valid blocklace `B`, and a strict two-thirds bond supermajority
`honestNodes ⊆ validators` that satisfies `HonestIn B`, any two blocks
finalized for the same wave under shared consensus parameters must agree. -/
theorem same_wave_finality_agreement
    (bonds : NodeId → ℕ) (validators : Finset NodeId)
    (B₁ B₂ B : Blocklace)
    (hV₁ : ValidBlocklace B₁) (hV₂ : ValidBlocklace B₂) (hV : ValidBlocklace B)
    (hsub₁ : SubBlocklace B₁ B) (hsub₂ : SubBlocklace B₂ B)
    (wave wavelength : ℕ) (hwl : 0 < wavelength)
    (sel : ℕ → Option NodeId)
    (honestNodes : Finset NodeId)
    (hH_sub : honestNodes ⊆ validators)
    (hH_maj : StrictTwoThirdsMaj bonds validators honestNodes)
    (hHonest : ∀ v ∈ honestNodes, HonestIn B v)
    (b₁ b₂ : BlockId)
    (hb₁ : FinalLeader bonds validators B₁ hV₁ wave wavelength sel b₁)
    (hb₂ : FinalLeader bonds validators B₂ hV₂ wave wavelength sel b₂) :
    b₁ = b₂ := by
  have hb₁' : FinalLeader bonds validators B hV wave wavelength sel b₁ :=
    FinalLeader_of_subBlocklace bonds validators B₁ B hV₁ hV wave wavelength sel hsub₁ b₁ hb₁
  have hb₂' : FinalLeader bonds validators B hV wave wavelength sel b₂ :=
    FinalLeader_of_subBlocklace bonds validators B₂ B hV₂ hV wave wavelength sel hsub₂ b₂ hb₂
  exact no_conflicting_finals bonds validators B hV wave wavelength hwl sel
    honestNodes hH_sub hH_maj hHonest b₁ b₂ hb₁' hb₂'

end CordialMiners
