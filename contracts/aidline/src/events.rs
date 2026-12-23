//! Contract events emitted for off-chain indexers.
//!
//! All entity-scoped events follow a uniform topic hierarchy:
//! - Topic 0: Action verb (`Symbol`)
//! - Topic 1: Primary entity (`campaign_id`, `action_id`, or primary actor/entity `Address`)
//! - Topic 2: Secondary key when applicable (`milestone_index`, `donor`, `sponsor`, `verifier`,
//!   `recipient`, `new_admin`, or `Role`)

use soroban_sdk::{Address, BytesN, Env, Event, String, Val, Vec, contractevent, symbol_short};

use crate::types::{CampaignKind, Role};

#[contractevent(topics = ["created"], data_format = "vec")]
pub struct CampaignCreated {
    #[topic]
    pub campaign_id: u64,
    pub creator: Address,
    pub beneficiary: Address,
    pub verifier: Address,
    pub kind: CampaignKind,
    pub goal: i128,
    pub deadline: u64,
    pub min_donation: i128,
}

#[contractevent(topics = ["donated"], data_format = "single-value")]
pub struct Donated {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub amount: i128,
}

/// Emitted when a milestone reaches its required verification threshold and
/// funds are released. When an emergency advance was previously drawn (or a
/// milestone payout is streamed), `net_transferred` reflects the actual
/// immediate token movement out of escrow (`0` when `emergency_advance == amount`).
pub struct MilestoneReleased {
    pub campaign_id: u64,
    pub index: u32,
    pub amount: i128,
    pub fee: i128,
    pub net_transferred: i128,
    pub proof_uri: String,
    pub cumulative_released: i128,
    pub is_completed: bool,
}

impl Event for MilestoneReleased {
    fn topics(&self, env: &Env) -> Vec<Val> {
        use soroban_sdk::IntoVal;
        (symbol_short!("released"), self.campaign_id, self.index).into_val(env)
    }

    fn data(&self, env: &Env) -> Val {
        use soroban_sdk::IntoVal;
        (
            self.amount,
            self.fee,
            self.net_transferred,
            &self.proof_uri,
            self.cumulative_released,
            self.is_completed,
        )
            .into_val(env)
    }
}

impl MilestoneReleased {
    pub fn publish(&self, env: &Env) {
        assert!(!self.proof_uri.is_empty(), "proof_uri must not be empty");
        env.events().publish_event(self);
    }
}

#[contractevent(topics = ["canceled"], data_format = "vec")]
pub struct CampaignCancelled {
    #[topic]
    pub campaign_id: u64,
    pub caller: Address,
    pub unreleased_amount: i128,
}

#[contractevent(topics = ["canceled"], data_format = "vec")]
pub struct CampaignCancelledWithReason {
    #[topic]
    pub campaign_id: u64,
    pub caller: Address,
    pub reason_uri: String,
    /// Unreleased escrow at cancellation time, matching [`CampaignCancelled`]
    /// so indexers can reconcile both cancellation entry points (#328).
    pub unreleased_amount: i128,
}

#[contractevent(topics = ["refunded"], data_format = "single-value")]
pub struct Refunded {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub amount: i128,
}

#[contractevent(topics = ["verifier"], data_format = "single-value")]
pub struct VerifierUpdated {
    #[topic]
    pub verifier: Address,
    pub active: bool,
}

#[contractevent(topics = ["vf_prof"], data_format = "single-value")]
pub struct VerifierProfileUpdated {
    #[topic]
    pub verifier: Address,
    pub profile_uri: String,
}

// ─── Admin change events ─────────────────────────────────────────────────────

/// Emitted when the admin transfers control to a new address.
#[contractevent(topics = ["adm_chng"], data_format = "single-value")]
pub struct AdminChanged {
    #[topic]
    pub old: Address,
    #[topic]
    pub new: Address,
}

/// Emitted when an admin nominates a new address for two-step admin transfer.
#[contractevent(topics = ["adm_prop"], data_format = "single-value")]
pub struct AdminProposed {
    #[topic]
    pub current_admin: Address,
    #[topic]
    pub pending_admin: Address,
}

/// Emitted when the pending admin accepts the transfer.
#[contractevent(topics = ["adm_acc"], data_format = "single-value")]
pub struct AdminAccepted {
    #[topic]
    pub old_admin: Address,
    #[topic]
    pub new_admin: Address,
}

/// Emitted when the current admin cancels a pending admin transfer.
#[contractevent(topics = ["adm_canc"], data_format = "single-value")]
pub struct AdminTransferCancelled {
    #[topic]
    pub current_admin: Address,
    #[topic]
    pub pending_admin: Address,
}

// ─── Issue #4: Verifier reassignment event ────────────────────────────────────

/// Emitted when the admin reassigns a campaign to a different verifier.
#[contractevent(topics = ["vf_reass"], data_format = "vec")]
pub struct VerifierReassigned {
    #[topic]
    pub campaign_id: u64,
    pub old_verifier: Address,
    pub new_verifier: Address,
}

/// Emitted when a campaign's beneficiary is updated via timelocked recovery.
#[contractevent(topics = ["ben_upd"], data_format = "vec")]
pub struct BeneficiaryUpdated {
    #[topic]
    pub campaign_id: u64,
    pub old_beneficiary: Address,
    pub new_beneficiary: Address,
}

// ─── Issue #27: Sponsor matching pools ────────────────────────────────────────

#[contractevent(topics = ["sp_depos"], data_format = "vec")]
pub struct SponsorPoolDeposited {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub sponsor: Address,
    pub amount: i128,
    pub ratio_bps: u32,
    pub cap: i128,
}

#[contractevent(topics = ["sp_match"], data_format = "vec")]
pub struct MatchingApplied {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub sponsor: Address,
    pub donor: Address,
    pub donation_amount: i128,
    pub matched_amount: i128,
}

#[contractevent(topics = ["sp_ret"], data_format = "single-value")]
pub struct SponsorPoolReturned {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub sponsor: Address,
    pub amount: i128,
}

// ─── Issue #29: Verifier bonds ────────────────────────────────────────────────

/// Emitted when the admin updates the required verifier bond amount.
#[contractevent(topics = ["bd_req"], data_format = "vec")]
pub struct BondRequirementUpdated {
    pub old_amount: i128,
    pub new_amount: i128,
}

#[contractevent(topics = ["vb_post"], data_format = "single-value")]
pub struct VerifierBondPosted {
    #[topic]
    pub verifier: Address,
    pub amount: i128,
}

#[contractevent(topics = ["vb_dereg"], data_format = "single-value")]
pub struct VerifierDeregistered {
    #[topic]
    pub verifier: Address,
    pub deregistered_at: u64,
}

#[contractevent(topics = ["vb_withd"], data_format = "single-value")]
pub struct BondWithdrawn {
    #[topic]
    pub verifier: Address,
    pub amount: i128,
}

#[contractevent(topics = ["vb_slash"], data_format = "single-value")]
pub struct BondSlashed {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub verifier: Address,
    pub slashed_amount: i128,
}

/// Emitted when the admin updates the verifier bond withdrawal delay.
#[contractevent(topics = ["bd_dly"], data_format = "vec")]
pub struct BondWithdrawDelayUpdated {
    pub old_delay: u64,
    pub new_delay: u64,
}

// ─── Issue #30: Pledges ───────────────────────────────────────────────────────

#[contractevent(topics = ["pl_creat"], data_format = "vec")]
pub struct PledgeCreated {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub pledge_id: u64,
    pub pledged_amount: i128,
}

#[contractevent(topics = ["pl_canc"], data_format = "single-value")]
pub struct PledgeCancelled {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub pledge_id: u64,
}

#[contractevent(topics = ["pl_pull"], data_format = "vec")]
pub struct PledgePulled {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub pledge_id: u64,
    pub pulled_amount: i128,
}

#[contractevent(topics = ["pl_skip"], data_format = "vec")]
pub struct PledgeSkipped {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub pledge_id: u64,
    pub reason: u32,
}

#[contractevent(topics = ["pl_settl"], data_format = "single-value")]
pub struct PledgeSettlement {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub milestone_index: u32,
    pub total_pledged_pulled: i128,
}

// ─── Issue #23: Emergency fast-track event ───────────────────────────────────

/// Emitted when a verifier releases an emergency advance for the first
/// milestone of an Emergency campaign. Indexers use this to track that the
/// advance has been paid and to deduct it from the subsequent normal
/// milestone release.
#[contractevent(topics = ["em_adv"], data_format = "vec")]
pub struct EmergencyAdvanceReleased {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub verifier: Address,
    /// Milestone index the advance is charged against (always 0).
    pub milestone_index: u32,
    /// Gross advance amount charged against milestone 0.
    pub amount: i128,
    /// Platform fee deducted from the advance and sent to the treasury.
    pub fee: i128,
}

// ─── Issue #114: donor votes to cancel ───────────────────────────────────────

/// Emitted when a donor votes to cancel a campaign.
#[contractevent(topics = ["cvote"], data_format = "vec")]
pub struct CancelVoted {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    /// The donor's contribution, which is their vote's weight.
    pub weight: i128,
    /// Total weight of all votes after this one.
    pub total: i128,
}

/// Emitted when a donor withdraws their cancel vote.
#[contractevent(topics = ["cvote_wd"], data_format = "vec")]
pub struct CancelVoteWithdrawn {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub donor: Address,
    pub weight: i128,
    pub total: i128,
}

// ─── Issue #117: streaming release ───────────────────────────────────────────

/// Emitted when the beneficiary claims what has vested from streamed milestones.
#[contractevent(topics = ["claimed"], data_format = "single-value")]
pub struct StreamClaimed {
    #[topic]
    pub campaign_id: u64,
    pub amount: i128,
}

// ─── Issue #115: challenge window ────────────────────────────────────────────

/// Emitted when a milestone approval is proposed and starts its challenge window.
#[contractevent(topics = ["proposed"], data_format = "single-value")]
pub struct MilestoneProposed {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub index: u32,
    pub ready_at: u64,
}

/// Emitted when a proposed approval is blocked and returns to pending.
#[contractevent(topics = ["blocked"], data_format = "single-value")]
pub struct MilestoneBlocked {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub index: u32,
    /// The admin, or the donor whose vote reached the quorum.
    pub by: Address,
}

/// Emitted when a proposed approval survives its window and is finalized.
#[contractevent(topics = ["finalized"], data_format = "single-value")]
pub struct MilestoneFinalized {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub index: u32,
}

// ─── Issue #111: slasher role ────────────────────────────────────────────────

/// Emitted when the admin changes who may slash verifier bonds.
#[contractevent(topics = ["slasher"], data_format = "single-value")]
pub struct SlasherChanged {
    #[topic]
    pub old: Address,
    #[topic]
    pub new: Address,
}

// ─── Issue #118: storage schema migration ────────────────────────────────────

/// Emitted by every `migrate` call. `from == to` when nothing was pending.
#[contractevent(topics = ["migrated"], data_format = "vec")]
pub struct Migrated {
    pub from: u32,
    pub to: u32,
}

// ─── Issue #116: split payouts ───────────────────────────────────────────────

/// Emitted once per beneficiary when a split-payout campaign pays out a
/// milestone or the emergency advance.
#[contractevent(topics = ["paid"], data_format = "single-value")]
pub struct BeneficiaryPaid {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub recipient: Address,
    pub amount: i128,
}

// ─── Issue #9: Multisig milestone approved event ───────────────────────────

/// Emitted when a verifier records their approval for a milestone.
#[contractevent(topics = ["approved"], data_format = "vec")]
pub struct MilestoneApproved {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub milestone_index: u32,
    pub verifier: Address,
    pub approvals_count: u32,
    pub threshold: u32,
}

/// Emitted when a verifier rejects a milestone submission.
#[contractevent(topics = ["ml_rej"], data_format = "vec")]
pub struct MilestoneRejected {
    #[topic]
    pub campaign_id: u64,
    #[topic]
    pub milestone_index: u32,
    pub verifier: Address,
    pub reason: u32,
    pub details_uri: String,
}

// ─── Issue #10: Token allowlist updated event ───────────────────────────────

/// Emitted when the admin adds or removes a token from the campaign allowlist.
#[contractevent(topics = ["tok_allow"], data_format = "single-value")]
pub struct TokenAllowlistUpdated {
    #[topic]
    pub token: Address,
    pub allowed: bool,
}

// ─── Emergency pause events ──────────────────────────────────────────────────

#[contractevent(topics = ["paused"], data_format = "single-value")]
pub struct ContractPaused {
    #[topic]
    pub admin: Address,
}

#[contractevent(topics = ["unpaused"], data_format = "single-value")]
pub struct ContractUnpaused {
    #[topic]
    pub admin: Address,
}

// ─── Upgrade event ───────────────────────────────────────────────────────────

#[contractevent(topics = ["upgraded"], data_format = "single-value")]
pub struct ContractUpgraded {
    pub new_wasm_hash: BytesN<32>,
}

// ─── Metadata update event ───────────────────────────────────────────────────

#[contractevent(topics = ["meta_upd"], data_format = "vec")]
pub struct MetadataUpdated {
    #[topic]
    pub campaign_id: u64,
    pub old_uri: String,
    pub new_uri: String,
}

// ─── Deadline extension event ────────────────────────────────────────────────

#[contractevent(topics = ["cmp_ext"], data_format = "vec")]
pub struct CampaignExtended {
    #[topic]
    pub campaign_id: u64,
    pub old_deadline: u64,
    pub new_deadline: u64,
}

// ─── Platform fee events ─────────────────────────────────────────────────────

#[contractevent(topics = ["fee_upd"], data_format = "single-value")]
pub struct PlatformFeeUpdated {
    pub fee_bps: u32,
}

#[contractevent(topics = ["tres_upd"], data_format = "single-value")]
pub struct TreasuryUpdated {
    #[topic]
    pub treasury: Address,
}

// ─── Issue #178: RBAC events ──────────────────────────────────────────────────

#[contractevent(topics = ["role_grnt"], data_format = "single-value")]
pub struct RoleGranted {
    #[topic]
    pub account: Address,
    #[topic]
    pub role: Role,
}

#[contractevent(topics = ["role_rvk"], data_format = "single-value")]
pub struct RoleRevoked {
    #[topic]
    pub account: Address,
    #[topic]
    pub role: Role,
}

// ─── Timelock events (issue #113) ────────────────────────────────────────────

#[contractevent(topics = ["tl_queue"], data_format = "single-value")]
pub struct ActionQueued {
    #[topic]
    pub action_id: u64,
    pub eta: u64,
}

#[contractevent(topics = ["tl_cancel"], data_format = "single-value")]
pub struct ActionCancelled {
    #[topic]
    pub action_id: u64,
}

#[contractevent(topics = ["tl_exec"], data_format = "single-value")]
pub struct ActionExecuted {
    #[topic]
    pub action_id: u64,
}

/// Emitted when a settled campaign's persistent state is pruned via archival.
#[contractevent(topics = ["archived"], data_format = "single-value")]
pub struct CampaignArchived {
    #[topic]
    pub campaign_id: u64,
}

// ─── Dust recovery ───────────────────────────────────────────────────────────

/// Emitted when the admin sweeps abandoned rounding dust or surplus balance.
#[contractevent(topics = ["dust_swp"], data_format = "single-value")]
pub struct DustSwept {
    #[topic]
    pub to: Address,
    #[topic]
    pub token: Address,
    pub amount: i128,
}
