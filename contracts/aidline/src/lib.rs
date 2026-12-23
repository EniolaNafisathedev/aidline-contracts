#![no_std]

//! Aidline: milestone based escrow for disaster relief and climate campaigns.
//!
//! Donations are held by the contract and only reach the beneficiary one
//! milestone at a time, after the campaign's verifier confirms the work was
//! done. If a campaign is cancelled or runs out of time, donors can reclaim
//! their share of whatever has not been released yet.
//!
//! # Crate interface for external consumers
//!
//! External Rust crates (such as integration test suites and the fuzz harness
//! in `fuzz/fuzz_targets/fuzz_contract.rs`) can import the contract type,
//! Soroban client, error enum, and domain types directly from the crate root:
//!
//! - [`Aidline`]: Contract entry point struct (`#[contract]`).
//! - [`AidlineClient`] and [`AidlineArgs`]: Client and argument builders
//!   generated at the crate root by `#[contract]` / `#[contractimpl]`.
//! - [`Error`]: Typed contract error enum returned by fallible entry points.
//! - Domain types and status bitflags re-exported from the internal types module.

mod errors;
mod events;
mod storage;
mod types;

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod test;

use soroban_sdk::{
    Address, BytesN, ContractExecutable, Env, String, Vec, contract, contractimpl, token,
};

/// Typed contract error enum returned by fallible [`Aidline`] entry points.
pub use errors::Error;
/// Public domain types and campaign status bitflags for external consumers.
pub use types::{
    Beneficiary, BondStatus, Campaign, CampaignKind, CampaignOptions, CampaignStatus,
    PendingApproval, Pledge, QueuedAction, RejectionReason, Role, STATUS_FLAG_ACTIVE,
    STATUS_FLAG_CANCELLED, STATUS_FLAG_COMPLETED, STATUS_FLAG_EXPIRED, SponsorPool,
    SponsorPoolStatus, Stream, TimelockedAction, VerifierBond, VerifierStats,
};

use events::{
    ActionCancelled, ActionExecuted, ActionQueued, AdminAccepted, AdminChanged, AdminProposed,
    AdminTransferCancelled, BeneficiaryPaid, BeneficiaryUpdated, BondRequirementUpdated, BondSlashed,
    BondWithdrawDelayUpdated, BondWithdrawn, CampaignArchived, CampaignCancelled,
    CampaignCancelledWithReason, CampaignCreated, CampaignExtended, CancelVoteWithdrawn, CancelVoted, ContractPaused, ContractUnpaused,
    ContractUpgraded, Donated, DustSwept, EmergencyAdvanceReleased, MatchingApplied, MetadataUpdated, Migrated, MilestoneApproved, MilestoneBlocked,
    MilestoneFinalized, MilestoneProposed, MilestoneRejected, MilestoneReleased,
    PlatformFeeUpdated, PledgeCancelled, PledgeCreated, PledgePulled, PledgeSettlement,
    PledgeSkipped, Refunded, RoleGranted, RoleRevoked, SlasherChanged, SponsorPoolDeposited,
    SponsorPoolReturned, StreamClaimed, TokenAllowlistUpdated, TreasuryUpdated, VerifierBondPosted,
    VerifierDeregistered, VerifierProfileUpdated, VerifierReassigned, VerifierUpdated,
};

const MAX_MILESTONES: u32 = 20;
/// Maximum bond withdrawal delay in seconds (90 days).
pub const MAX_BOND_WITHDRAW_DELAY: u64 = 90 * 86_400;
/// Maximum length in bytes for metadata and proof URIs.
const MAX_URI_LENGTH: u32 = 256;
/// Maximum length in bytes for milestone proof URIs.
pub const MAX_PROOF_URI_LENGTH: u32 = 500;
/// Maximum length in bytes for campaign metadata URIs.
pub const MAX_METADATA_URI_LENGTH: u32 = 500;
/// Minimum donation amount accepted by the contract to eliminate storage dust spam.
pub const MIN_DONATION_AMOUNT: i128 = 10;
/// Maximum matching ratio (100 % = 10 000 bps).
const MAX_RATIO_BPS: u32 = 10_000;
/// Minimum deposit and cap for a sponsor matching pool (Issue #158).
pub const MIN_SPONSOR_POOL: i128 = 1_000_000;
/// Maximum platform fee in basis points (200 bps = 2.00%).
const MAX_PLATFORM_FEE_BPS: u32 = 200;
/// Reason code emitted in PledgeSkipped when the donor has no allowance.
const SKIP_REASON_NO_ALLOWANCE: u32 = 1;
/// Reason code emitted in PledgeSkipped when the pledge is fully consumed.
const SKIP_REASON_EXHAUSTED: u32 = 2;
/// Reason code emitted in PledgeSkipped when multiplication overflows.
const SKIP_REASON_OVERFLOW: u32 = 3;
/// Reason code: the pledging donor's wallet holds no tokens.
const SKIP_REASON_INSUFFICIENT_BALANCE: u32 = 4;
/// Reason code: the token contract rejected the `transfer_from` call.
const SKIP_REASON_TRANSFER_FAILED: u32 = 5;

/// Maximum duration (in seconds) for a one-time deadline extension (30 days).
const MAX_DEADLINE_EXTENSION: u64 = 30 * 86_400;

/// Maximum number of times a campaign's verifier may be reassigned.
pub const MAX_VERIFIER_REASSIGNMENTS: u32 = 2;

/// Longest challenge window a campaign may set, in seconds (Issue #115).
pub const MAX_CHALLENGE_WINDOW: u64 = 14 * 86_400;

/// Share of `raised`, in basis points, that donors' block votes must reach to
/// block a proposed approval without the admin (Issue #115).
pub const BLOCK_QUORUM_BPS: i128 = 3_000;
/// Seconds a queued admin action must wait before anyone may execute it.
pub const TIMELOCK_DELAY: u64 = 2 * 86_400;

/// Seconds after the delay during which a queued action can still be executed.
pub const TIMELOCK_GRACE_PERIOD: u64 = 7 * 86_400;
/// Seconds a campaign must go without progress (campaign start or the last
/// approved milestone, whichever is later) before donors can cancel it by vote.
pub const STALL_PERIOD: u64 = 14 * 86_400;

/// Share of `raised`, in basis points, that cancel votes must reach.
pub const CANCEL_VOTE_BPS: i128 = 5_000;
/// Version of the stored data layout this build reads and writes (Issue #118).
/// Bump it when a stored struct changes and add the step to `migrate`.
pub const SCHEMA_VERSION: u32 = 1;

/// Most beneficiaries a split-payout campaign may name (Issue #116).
pub const MAX_BENEFICIARIES: u32 = 10;
/// Maximum page limit for paginated donor enumeration.
const MAX_DONORS_PAGE_LIMIT: u32 = 50;

/// The emergency advance is capped at 20% of the campaign goal (200 bps out of
/// 1000, or equivalently goal / 5).  Integer arithmetic: advance = goal / 5
/// (rounds down, so the cap is never exceeded).
const EMERGENCY_ADVANCE_BPS: i128 = 2_000; // 20% in basis points
const BPS_DENOM: i128 = 10_000;

/// Aidline Soroban escrow contract.
///
/// The `#[contract]` macro generates [`AidlineClient`] and [`AidlineArgs`] at
/// the crate root so external crates (integration tests and the fuzz harness)
/// can invoke contract entry points via `aidline::{Aidline, AidlineClient}`.
#[contract]
pub struct Aidline;

#[contractimpl]
impl Aidline {
    /// Initialises the contract, storing the `admin` address and the `token`
    /// (a Stellar Asset Contract such as USDC) used for all campaigns.
    ///
    /// Called once at deployment time; may not be called again.
    ///
    /// # Errors
    /// This function does not return errors; panics if storage is unavailable
    /// or if `admin` and `token` are invalid (e.g. identical or self-referential).
    pub fn __constructor(env: Env, admin: Address, token: Address) {
        if admin == token {
            panic!("admin and token must be distinct");
        }
        let contract = env.current_contract_address();
        if admin == contract || token == contract {
            panic!("admin and token cannot be self address");
        }

        storage::set_admin(&env, &admin);
        storage::set_token(&env, &token);
        storage::set_token_allowed(&env, &token, true);
        storage::set_schema_version(&env, SCHEMA_VERSION);
        storage::bump_instance(&env);
    }

    // ─── Admin ────────────────────────────────────────────────────────────────

    /// Grants `role` to `account`.
    ///
    /// Only the primary admin may call this. Emits [`RoleGranted`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin or `account` is the
    ///   contract address itself.
    pub fn grant_role(env: Env, role: Role, account: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        if account == env.current_contract_address() {
            return Err(Error::Unauthorized);
        }
        // #338: Role::Admin is exclusive to the primary admin rotated via
        // propose_admin/accept_admin; secondary grants would persist as
        // shadow admins across admin handover.
        if matches!(role, Role::Admin) {
            return Err(Error::Unauthorized);
        }
        storage::set_role(&env, role, &account, true);
        RoleGranted { role, account }.publish(&env);
        Ok(())
    }

    /// Revokes `role` from `account`.
    ///
    /// Only the primary admin may call this. Emits [`RoleRevoked`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn revoke_role(env: Env, role: Role, account: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::set_role(&env, role, &account, false);
        RoleRevoked { role, account }.publish(&env);
        Ok(())
    }

    /// Returns `true` if `account` holds `role` (or is the primary admin for `Role::Admin`).
    pub fn has_role(env: Env, role: Role, account: Address) -> bool {
        storage::has_role(&env, role, &account)
    }

    /// Registers `verifier` as an active verifier.
    ///
    /// Only the admin or an account with [`Role::VerifierManager`] may call
    /// this function. Emits [`VerifierUpdated`] with `active = true`.
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: `caller` lacks admin or
    ///   [`Role::VerifierManager`] authorization, or `verifier` is the
    ///   contract address itself.
    /// - [`Error::BondNotWithdrawable`]: `verifier` has a bond in
    ///   [`BondStatus::PendingWithdrawal`]; they must finish withdrawing it or
    ///   re-bond through [`register_with_bond`] instead of bypassing bond
    ///   custody (#337).
    pub fn add_verifier(env: Env, caller: Address, verifier: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        Self::require_role(&env, &caller, Role::VerifierManager)?;
        storage::bump_instance(&env);
        if verifier == env.current_contract_address() {
            return Err(Error::Unauthorized);
        }
        // #337: re-adding a deregistered verifier whose bond is still in
        // PendingWithdrawal would make them active again while their collateral
        // stays withdrawable.
        if let Some(bond) = storage::verifier_bond(&env, &verifier)
            && bond.status == BondStatus::PendingWithdrawal
        {
            return Err(Error::BondNotWithdrawable);
        }
        storage::set_verifier(&env, &verifier, true);
        VerifierUpdated {
            verifier,
            active: true,
        }
        .publish(&env);
        Ok(())
    }

    /// Deactivates `verifier`, preventing them from approving future milestones.
    ///
    /// Only the admin or an account with [`Role::VerifierManager`] may call
    /// this function. Campaigns previously assigned to the verifier will freeze
    /// until the campaign is cancelled or reassigned via [`reassign_verifier`].
    /// Emits [`VerifierUpdated`] with `active = false`.
    ///
    /// If the verifier has an active bond it moves to `PendingWithdrawal` (as in
    /// [`deregister_verifier`]) and [`VerifierDeregistered`] is emitted, so the
    /// bond can always be withdrawn after the delay.
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: `caller` lacks admin or
    ///   [`Role::VerifierManager`] authorization.
    pub fn remove_verifier(env: Env, caller: Address, verifier: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        Self::require_role(&env, &caller, Role::VerifierManager)?;
        storage::bump_instance(&env);
        storage::set_verifier(&env, &verifier, false);
        storage::remove_verifier_profile(&env, &verifier); // #336

        if let Some(mut bond) = storage::verifier_bond(&env, &verifier)
            && bond.status == BondStatus::Active
        {
            let now = env.ledger().timestamp();
            bond.status = BondStatus::PendingWithdrawal;
            bond.deregistered_at = now;
            storage::save_verifier_bond(&env, &bond);
            VerifierDeregistered {
                verifier: verifier.clone(),
                deregistered_at: now,
            }
            .publish(&env);
        }

        VerifierUpdated {
            verifier,
            active: false,
        }
        .publish(&env);
        Ok(())
    }

    /// Sets an off-chain profile URI for a registered `verifier`.
    ///
    /// Only the admin may call this, and only for verifiers currently registered.
    /// `profile_uri` must not exceed [`MAX_URI_LENGTH`] bytes. Emits [`VerifierProfileUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::UriTooLong`]: `profile_uri` exceeds [`MAX_URI_LENGTH`] bytes.
    /// - [`Error::NotVerifier`]: `verifier` is not currently registered.
    /// Sets an off-chain profile URI for a registered `verifier`.
    ///
    /// The admin or a [`Role::VerifierManager`] holder may call this (#335),
    /// matching add_verifier/remove_verifier authorization so delegated
    /// managers can complete verifier onboarding. `profile_uri` must not
    /// exceed [`MAX_URI_LENGTH`] bytes and the verifier must be registered.
    /// Emits [`VerifierProfileUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is neither admin nor
    ///   [`Role::VerifierManager`].
    /// - [`Error::UriTooLong`]: URI exceeds [`MAX_URI_LENGTH`].
    /// - [`Error::NotVerifier`]: verifier is not currently registered.
    pub fn set_verifier_profile(
        env: Env,
        caller: Address,
        verifier: Address,
        profile_uri: String,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        let admin = storage::admin(&env)?;
        if caller != admin && !storage::has_role(&env, Role::VerifierManager, &caller) {
            return Err(Error::Unauthorized);
        }
        storage::bump_instance(&env);
        if profile_uri.len() > MAX_URI_LENGTH {
            return Err(Error::UriTooLong);
        }
        if !storage::is_verifier(&env, &verifier) {
            return Err(Error::NotVerifier);
        }
        storage::set_verifier_profile(&env, &verifier, &profile_uri);
        VerifierProfileUpdated {
            verifier,
            profile_uri,
        }
        .publish(&env);
        Ok(())
    }

    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the current admin, or
    ///   `new_admin` is the contract address itself, which can never sign.
    pub fn set_admin(env: Env, new_admin: Address) {
        let old_admin = storage::admin(&env).unwrap_or_else(|err| env.panic_with_error(err));
        old_admin.require_auth();
        // #332: a contract-address admin can never authorize anything, so it
        // would permanently lock administrative control.
        if new_admin == env.current_contract_address() {
            env.panic_with_error(Error::Unauthorized);
        }
        storage::bump_instance(&env);
        storage::set_admin(&env, &new_admin);
        storage::remove_pending_admin(&env);
        AdminChanged {
            old: old_admin,
            new: new_admin,
        }
        .publish(&env);
    }

    /// Nominates `candidate` to take over admin control in a two-step transfer.
    ///
    /// Only the current admin may call this. The current admin retains full
    /// administrative authority until `candidate` explicitly accepts via
    /// [`accept_admin`]. Calling this again replaces any pending nomination.
    /// Alias for [`propose_admin`].
    ///
    /// Delegates directly to [`propose_admin`] and emits [`AdminProposed`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the current admin, or
    ///   `candidate` is the contract address itself.
    /// - [`Error::InvalidAmount`]: `candidate` is already the current admin.
    pub fn nominate_admin(env: Env, candidate: Address) -> Result<(), Error> {
        Self::propose_admin(env, candidate)
    }

    /// Proposes transferring admin control to `new_admin`.
    ///
    /// Only the current admin may call this. The transfer is not finalized
    /// until `new_admin` calls [`accept_admin`]. Calling this again replaces
    /// any existing pending proposal. Emits [`AdminProposed`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the current admin, or
    ///   `new_admin` is the contract address itself.
    /// - [`Error::InvalidAmount`]: `new_admin` is already the current admin.
    pub fn propose_admin(env: Env, new_admin: Address) -> Result<(), Error> {
        let current_admin = storage::admin(&env)?;
        current_admin.require_auth();
        if new_admin == env.current_contract_address() {
            return Err(Error::Unauthorized);
        }
        if new_admin == current_admin {
            return Err(Error::InvalidAmount);
        }
        storage::bump_instance(&env);
        storage::set_pending_admin(&env, &new_admin);
        AdminProposed {
            current_admin,
            pending_admin: new_admin,
        }
        .publish(&env);
        Ok(())
    }

    /// Finalizes a pending admin transfer.
    ///
    /// Must be called with authorization from the pending admin set via
    /// [`propose_admin`]. Updates the stored admin, clears the pending proposal,
    /// and emits [`AdminAccepted`] and [`AdminChanged`].
    ///
    /// # Errors
    /// - [`Error::NoPendingAdmin`]: no admin transfer proposal is currently pending.
    /// - [`Error::Unauthorized`]: caller is not the pending admin.
    pub fn accept_admin(env: Env) -> Result<(), Error> {
        let pending = storage::pending_admin(&env).ok_or(Error::NoPendingAdmin)?;
        pending.require_auth();
        storage::bump_instance(&env);
        let old_admin = storage::admin(&env)?;
        storage::set_admin(&env, &pending);
        storage::remove_pending_admin(&env);

        AdminAccepted {
            old_admin: old_admin.clone(),
            new_admin: pending.clone(),
        }
        .publish(&env);

        AdminChanged {
            old: old_admin,
            new: pending,
        }
        .publish(&env);

        Ok(())
    }

    /// Cancels a pending admin transfer nomination.
    ///
    /// Only the current admin may call this. Clears the pending admin
    /// nomination and emits [`AdminTransferCancelled`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the current admin.
    /// - [`Error::NoPendingAdmin`]: no admin transfer proposal is currently pending.
    pub fn cancel_admin_transfer(env: Env) -> Result<(), Error> {
        let current_admin = storage::admin(&env)?;
        current_admin.require_auth();
        let pending_admin = storage::pending_admin(&env).ok_or(Error::NoPendingAdmin)?;
        storage::bump_instance(&env);
        storage::remove_pending_admin(&env);

        AdminTransferCancelled {
            current_admin,
            pending_admin,
        }
        .publish(&env);

        Ok(())
    }

    /// Pauses the contract in emergencies.
    ///
    /// Only the admin may call this. While paused, `donate`, `approve_milestone`,
    /// `create_campaign`, `emergency_fast_track`, and `deposit_sponsor_pool`
    /// fail with [`Error::Paused`].
    /// Refunds keep working so donors are never locked in. Emits [`ContractPaused`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn pause(env: Env) {
        let admin = storage::admin(&env).unwrap_or_else(|err| env.panic_with_error(err));
        admin.require_auth();
        storage::bump_instance(&env);
        storage::set_paused(&env, true);
        ContractPaused { admin }.publish(&env);
    }

    /// Unpauses the contract, restoring normal operation.
    ///
    /// Only the admin may call this. Emits [`ContractUnpaused`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn unpause(env: Env) {
        let admin = storage::admin(&env).unwrap_or_else(|err| env.panic_with_error(err));
        admin.require_auth();
        storage::bump_instance(&env);
        storage::set_paused(&env, false);
        ContractUnpaused { admin }.publish(&env);
    }

    /// Upgrades the contract's Wasm executable to `new_wasm_hash`.
    ///
    /// Only the current admin may call this. The new Wasm code must already
    /// be installed on-chain. Emits [`ContractUpgraded`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::InvalidAmount`]: `new_wasm_hash` is the all-zero hash.
    pub fn upgrade(env: Env, new_wasm_hash: BytesN<32>) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        Self::upgrade_impl(&env, new_wasm_hash)
    }
    fn upgrade_impl(env: &Env, new_wasm_hash: BytesN<32>) -> Result<(), Error> {
        storage::bump_instance(env);
        // #343: reject the all-zero default hash with a typed error so
        // deployment automation fails early instead of at ledger execution.
        let zero_hash = BytesN::from_array(env, &[0u8; 32]);
        if new_wasm_hash == zero_hash {
            return Err(Error::InvalidAmount);
        }
        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(new_wasm_hash.clone()));
        ContractUpgraded { new_wasm_hash }.publish(env);
        Ok(())
    }

    // ─── Storage schema (Issue #118) ──────────────────────────────────────────

    /// Returns the version of the stored data layout. `0` means the data was
    /// written before versioning existed and [`migrate`] has not run yet.
    pub fn schema_version(env: Env) -> u32 {
        storage::schema_version(&env)
    }

    /// Upgrades stored data to [`SCHEMA_VERSION`], one version at a time, and
    /// returns the resulting version.
    ///
    /// Only the admin may call this. Until it has run after an upgrade that
    /// raised [`SCHEMA_VERSION`], the state-changing entry points fail with
    /// [`Error::MigrationPending`]. Calling it when nothing is pending changes
    /// nothing. Emits [`Migrated`] on every call.
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn migrate(env: Env) -> u32 {
        storage::admin(&env)
            .unwrap_or_else(|err| env.panic_with_error(err))
            .require_auth();
        let from = storage::schema_version(&env);
        let mut version = from;
        while version < SCHEMA_VERSION {
            // Each arm upgrades the stored data from `version` to `version + 1`.
            #[allow(clippy::single_match)]
            match version {
                // 0 -> 1: the layout is unchanged; this step only marks the
                // existing data as versioned.
                0 => {}
                _ => {}
            }
            version += 1;
        }
        storage::set_schema_version(&env, version);
        storage::bump_instance(&env);
        Migrated { from, to: version }.publish(&env);
        version
    }

    // ─── Platform Fee and Treasury (admin only) ───────────────────────────────

    /// Sets the platform fee in basis points.
    ///
    /// Only the admin may call this. The fee is capped at 200 basis points (2.00%).
    /// Setting `fee_bps` to `0` disables the platform fee (default).
    /// Emits [`PlatformFeeUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::InvalidAmount`]: `fee_bps` exceeds 200 basis points.
    pub fn set_platform_fee(env: Env, fee_bps: u32) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        Self::set_platform_fee_impl(&env, fee_bps)
    }
    fn set_platform_fee_impl(env: &Env, fee_bps: u32) -> Result<(), Error> {
        storage::bump_instance(env);
        if fee_bps > MAX_PLATFORM_FEE_BPS {
            return Err(Error::InvalidAmount);
        }
        if fee_bps > 0 && storage::treasury(env).is_none() {
            // #341: non-zero fee without a treasury reads as a fee while
            // release_milestone collects nothing.
            return Err(Error::Unauthorized);
        }
        storage::set_platform_fee(env, fee_bps);
        PlatformFeeUpdated { fee_bps }.publish(env);
        Ok(())
    }

    /// Sets the platform treasury address that receives milestone release fees.
    ///
    /// Only the admin may call this. Emits [`TreasuryUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn set_treasury(env: Env, treasury: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        Self::set_treasury_impl(&env, treasury)
    }
    fn set_treasury_impl(env: &Env, treasury: Address) -> Result<(), Error> {
        if treasury == env.current_contract_address() {
            // #342: treasury set to the contract traps fees as surplus.
            return Err(Error::Unauthorized);
        }
        storage::bump_instance(env);
        storage::set_treasury(env, &treasury);
        TreasuryUpdated { treasury }.publish(env);
        Ok(())
    }

    /// Sweeps surplus contract token balance (such as rounding dust left over
    /// after all refunds on finalized campaigns have been claimed) to `to`.
    ///
    /// Only the admin may call this. Computes total active contract obligations
    /// for `token` (unreleased campaign escrow, slashed recovery reserves,
    /// unclaimed streams, active sponsor pools, and active or
    /// pending-withdrawal verifier bonds) and restricts the transfer strictly
    /// to `actual_balance - obligations` (clamped at `0`). Emits [`DustSwept`]
    /// and returns the amount swept.
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin, or `to` is the
    ///   contract address itself.
    /// - [`Error::TokenTransferFailed`]: transferring the surplus dust to `to`
    ///   failed.
    pub fn sweep_dust(env: Env, token: Address, to: Address) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::bump_instance(&env);
        let contract = env.current_contract_address();
        if to == contract {
            return Err(Error::Unauthorized);
        }

        let actual_balance = token::Client::new(&env, &token).balance(&contract);
        let obligations = Self::compute_total_obligations(&env, &token);
        let surplus = (actual_balance - obligations).max(0);

        if surplus > 0 {
            Self::safe_transfer(&env, &token, &contract, &to, surplus)?;
        }

        DustSwept {
            to,
            token,
            amount: surplus,
        }
        .publish(&env);
        Ok(surplus)
    }

    // ─── Token Allowlist (admin only) ─────────────────────────────────────────

    /// Adds `token` to the list of allowed campaign tokens.
    ///
    /// Only the admin may call this. Emits [`TokenAllowlistUpdated`].
    pub fn add_allowed_token(env: Env, token: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::bump_instance(&env);
        storage::set_token_allowed(&env, &token, true);
        TokenAllowlistUpdated {
            token,
            allowed: true,
        }
        .publish(&env);
        Ok(())
    }

    /// Removes `token` from the list of allowed campaign tokens.
    ///
    /// Only the admin may call this. Emits [`TokenAllowlistUpdated`].
    pub fn remove_allowed_token(env: Env, token: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::bump_instance(&env);
        storage::set_token_allowed(&env, &token, false);
        TokenAllowlistUpdated {
            token,
            allowed: false,
        }
        .publish(&env);
        Ok(())
    }

    /// Returns `true` if `token` is currently on the allowlist for new campaigns.
    pub fn is_token_allowed(env: Env, token: Address) -> bool {
        storage::is_token_allowed(&env, &token)
    }

    // ─── Bond configuration (admin only) ──────────────────────────────────────

    /// Sets the minimum bond amount a verifier must post when calling
    /// [`register_with_bond`].
    ///
    /// Only the admin may call this. Setting `amount` to `0` disables the bond
    /// requirement. Emits [`BondRequirementUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::InvalidAmount`]: `amount` is negative.
    pub fn set_bond_requirement(env: Env, amount: i128) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        if storage::is_timelock_enforced(&env) { return Err(Error::Unauthorized); }
        storage::bump_instance(&env);
        Self::set_bond_requirement_impl(&env, amount)
    }

    fn set_bond_requirement_impl(env: &Env, amount: i128) -> Result<(), Error> {
        if amount < 0 {
            return Err(Error::InvalidAmount);
        }
        let old_amount = storage::bond_requirement(env);
        storage::set_bond_requirement(env, amount);
        BondRequirementUpdated {
            old_amount,
            new_amount: amount,
        }
        .publish(env);
        Ok(())
    }

    /// Sets the delay (in seconds) a verifier must wait after deregistering
    /// before they can withdraw their bond.
    ///
    /// Only the admin may call this. A non-zero delay gives the admin time to
    /// slash a fraudulent verifier before they can withdraw funds. Capped at
    /// [`MAX_BOND_WITHDRAW_DELAY`] (90 days). Emits [`BondWithdrawDelayUpdated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::InvalidAmount`]: `delay` exceeds [`MAX_BOND_WITHDRAW_DELAY`].
    pub fn set_bond_withdraw_delay(env: Env, delay: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        if storage::is_timelock_enforced(&env) { return Err(Error::Unauthorized); }
        storage::bump_instance(&env);
        Self::set_bond_withdraw_delay_impl(&env, delay)
    }

    fn set_bond_withdraw_delay_impl(env: &Env, delay: u64) -> Result<(), Error> {
        if delay > MAX_BOND_WITHDRAW_DELAY {
            return Err(Error::InvalidAmount);
        }
        let old_delay = storage::bond_withdraw_delay(env);
        storage::set_bond_withdraw_delay(env, delay);
        BondWithdrawDelayUpdated {
            old_delay,
            new_delay: delay,
        }
        .publish(env);
        Ok(())
    }

    // ─── Bonded verifier registration ─────────────────────────────────────────

    /// Registers `verifier` and transfers their bond into escrow.
    ///
    /// The caller must be `verifier` (auth enforced). `bond_amount` must be at
    /// least the value returned by [`bond_requirement`] and must be > 0. The
    /// tokens are transferred from `verifier` to the contract immediately.
    /// Emits [`VerifierBondPosted`].
    ///
    /// # Errors
    /// - [`Error::BondRequired`]: `bond_amount` is below the required minimum
    ///   or is zero.
    /// - [`Error::Unauthorized`]: `verifier` is already registered or is the
    ///   contract address itself.
    /// - [`Error::TokenTransferFailed`]: transferring the bond from `verifier`
    ///   to the contract failed (e.g. insufficient balance, missing
    ///   authorization, or asset contract restrictions).
    pub fn register_with_bond(env: Env, verifier: Address, bond_amount: i128) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        verifier.require_auth();
        storage::bump_instance(&env);
        if verifier == env.current_contract_address() {
            return Err(Error::Unauthorized);
        }

        let required = storage::bond_requirement(&env);
        if bond_amount < required || bond_amount <= 0 {
            return Err(Error::BondRequired);
        }

        if storage::is_verifier(&env, &verifier) {
            return Err(Error::Unauthorized);
        }

        let mut bond_to_archive: Option<VerifierBond> = None;
        if let Some(existing_bond) = storage::verifier_bond(&env, &verifier) {
            match existing_bond.status {
                BondStatus::Active | BondStatus::PendingWithdrawal => {
                    return Err(Error::Unauthorized);
                }
                BondStatus::Withdrawn | BondStatus::Slashed => {
                    bond_to_archive = Some(existing_bond);
                }
            }
        }

        Self::transfer_if_positive(
            &env,
            &storage::token(&env)?,
            &verifier,
            &env.current_contract_address(),
            bond_amount,
        )?;

        if let Some(existing_bond) = bond_to_archive {
            storage::archive_verifier_bond(&env, &verifier, &existing_bond);
        }

        let bond = VerifierBond {
            verifier: verifier.clone(),
            amount: bond_amount,
            remaining: bond_amount,
            status: BondStatus::Active,
            deregistered_at: 0,
        };
        storage::save_verifier_bond(&env, &bond);
        storage::set_total_bonded(&env, storage::total_bonded(&env) + bond_amount);
        storage::set_verifier(&env, &verifier, true);

        VerifierBondPosted {
            verifier,
            amount: bond_amount,
        }
        .publish(&env);

        Ok(())
    }

    /// Deregisters `verifier`, beginning the bond withdrawal delay countdown.
    ///
    /// Either the verifier themselves or the admin may call this. Explicitly
    /// requires `verifier.require_auth()` for self-deregistration or
    /// `admin.require_auth()` when `caller != verifier`. The verifier is
    /// removed from the active registry immediately, and their bond enters
    /// `PendingWithdrawal` status until the delay set by
    /// [`set_bond_withdraw_delay`] has elapsed. Emits [`VerifierDeregistered`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: `caller` is neither `verifier` nor the admin.
    /// - [`Error::NotVerifier`]: `verifier` is not currently registered.
    pub fn deregister_verifier(env: Env, caller: Address, verifier: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        if caller != verifier && Self::require_role(&env, &caller, Role::VerifierManager).is_err() {
            return Err(Error::Unauthorized);
        }
        storage::bump_instance(&env);

        if !storage::is_verifier(&env, &verifier) {
            return Err(Error::NotVerifier);
        }

        storage::set_verifier(&env, &verifier, false);
        storage::remove_verifier_profile(&env, &verifier); // #336

        let now = env.ledger().timestamp();

        if let Some(mut bond) = storage::verifier_bond(&env, &verifier) {
            bond.status = BondStatus::PendingWithdrawal;
            bond.deregistered_at = now;
            storage::save_verifier_bond(&env, &bond);
        }

        VerifierDeregistered {
            verifier,
            deregistered_at: now,
        }
        .publish(&env);

        Ok(())
    }

    /// Withdraws the verifier's remaining bond back to their wallet.
    ///
    /// Requires auth from `verifier`. The bond must be in `PendingWithdrawal`
    /// status and the withdrawal delay must have elapsed since deregistration.
    /// Emits [`BondWithdrawn`] and returns the amount transferred.
    ///
    /// # Errors
    /// - [`Error::BondNotFound`]: no bond record exists for `verifier`.
    /// - [`Error::BondNotWithdrawable`]: bond is not in `PendingWithdrawal`
    ///   status, the remaining amount is zero, or `verifier` is still an
    ///   active verifier (#337).
    /// - [`Error::WithdrawDelayNotMet`]: the required delay since
    ///   deregistration has not yet elapsed.
    /// - [`Error::TokenTransferFailed`]: transferring the bond back to
    ///   `verifier` failed (e.g. asset contract freeze or transfer limit).
    pub fn withdraw_bond(env: Env, verifier: Address) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        verifier.require_auth();
        storage::bump_instance(&env);

        let mut bond = storage::verifier_bond(&env, &verifier).ok_or(Error::BondNotFound)?;

        // #337: an active verifier's bond is live collateral, so it can never
        // be drained through the withdrawal path.
        if storage::is_verifier(&env, &verifier) {
            return Err(Error::BondNotWithdrawable);
        }

        if bond.status != BondStatus::PendingWithdrawal {
            return Err(Error::BondNotWithdrawable);
        }

        // The bond is the collateral for every campaign the verifier is still
        // responsible for, so it stays slashable until they are all finished.
        if storage::active_campaigns(&env, &verifier) > 0 {
            return Err(Error::VerifierHasActiveCampaigns);
        }

        let delay = storage::bond_withdraw_delay(&env);
        let elapsed = env
            .ledger()
            .timestamp()
            .saturating_sub(bond.deregistered_at);
        if elapsed < delay {
            return Err(Error::WithdrawDelayNotMet);
        }

        let withdrawable = bond.remaining;
        if withdrawable <= 0 {
            return Err(Error::BondNotWithdrawable);
        }

        bond.remaining = 0;
        bond.status = BondStatus::Withdrawn;
        storage::save_verifier_bond(&env, &bond);
        storage::set_total_bonded(
            &env,
            storage::total_bonded(&env).saturating_sub(withdrawable),
        );

        Self::transfer_if_positive(
            &env,
            &storage::token(&env)?,
            &env.current_contract_address(),
            &verifier,
            withdrawable,
        )?;

        BondWithdrawn {
            verifier,
            amount: withdrawable,
        }
        .publish(&env);

        Ok(withdrawable)
    }

    /// Slashes `slash_amount` from `verifier`'s bond and credits it to
    /// `campaign_id`'s slashed recovery pool so it is distributed to donors pro-rata on refund.
    ///
    /// Only the slasher may call this (the admin unless [`set_slasher`] named
    /// someone else). The slash amount must not exceed the verifier's remaining
    /// bond. Emits [`BondSlashed`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the slasher.
    /// - [`Error::InvalidAmount`]: `slash_amount` is zero or negative, or
    ///   `campaign_id` has raised no funds (nothing to compensate donors for).
    /// - [`Error::BondNotFound`]: no bond record exists for `verifier`.
    /// - [`Error::BondNotWithdrawable`]: bond has already been withdrawn.
    /// - [`Error::SlashExceedsBond`]: `slash_amount` exceeds remaining bond.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is completed.
    /// - [`Error::NotVerifier`]: `verifier` is not assigned to `campaign_id`.
    pub fn slash_verifier(
        env: Env,
        caller: Address,
        verifier: Address,
        campaign_id: u64,
        slash_amount: i128,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        if storage::is_timelock_enforced(&env) { return Err(Error::Unauthorized); }
        if caller != storage::slasher(&env)? && !storage::has_role(&env, Role::Slasher, &caller) {
            return Err(Error::Unauthorized);
        }
        Self::slash_verifier_impl(env, verifier, campaign_id, slash_amount)
    }

    fn slash_verifier_impl(
        env: Env,
        verifier: Address,
        campaign_id: u64,
        slash_amount: i128,
    ) -> Result<(), Error> {
        if slash_amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut bond = storage::verifier_bond(&env, &verifier).ok_or(Error::BondNotFound)?;

        if bond.status == BondStatus::Withdrawn {
            return Err(Error::BondNotWithdrawable);
        }
        if slash_amount > bond.remaining {
            return Err(Error::SlashExceedsBond);
        }

        let campaign = storage::campaign(&env, campaign_id)?;
        if campaign.status == CampaignStatus::Completed {
            return Err(Error::CampaignNotActive);
        }
        if !campaign.verifiers.contains(&verifier) {
            return Err(Error::NotVerifier);
        }
        if campaign.raised <= 0 {
            return Err(Error::InvalidAmount);
        }

        let obligation_before = Self::campaign_obligation(&env, &campaign);
        bond.remaining -= slash_amount;
        if bond.remaining == 0 {
            bond.status = BondStatus::Slashed;
        }
        storage::save_verifier_bond(&env, &bond);
        // Transition slashed collateral from bond custody into campaign recovery
        // custody without double-counting in campaign.raised.
        storage::set_total_bonded(
            &env,
            storage::total_bonded(&env).saturating_sub(slash_amount),
        );
        Self::bump_verifier(&env, &verifier, |s| s.total_slashed += slash_amount);

        let recovery = storage::slashed_recovery(&env, campaign_id);
        storage::set_slashed_recovery(&env, campaign_id, recovery + slash_amount);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        BondSlashed {
            verifier: verifier.clone(),
            campaign_id,
            slashed_amount: slash_amount,
        }
        .publish(&env);

        Ok(())
    }

    /// Names the address that may slash verifier bonds, for example a multisig
    /// account separate from the admin key.
    ///
    /// Only the admin may call this. Until it is called the slasher is the
    /// admin. Once another address is set the admin can no longer slash unless
    /// they set themselves again. Emits [`SlasherChanged`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    pub fn set_slasher(env: Env, slasher: Address) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        Self::set_slasher_impl(&env, slasher)
    }
    fn set_slasher_impl(env: &Env, slasher: Address) -> Result<(), Error> {
        if slasher == env.current_contract_address() {
            // #342: the contract cannot sign, so it must never be the slasher.
            return Err(Error::Unauthorized);
        }
        let old = storage::slasher(env)?;
        storage::set_slasher(env, &slasher);
        storage::bump_instance(env);
        SlasherChanged { old, new: slasher }.publish(env);
        Ok(())
    }

    /// Returns the address that may slash verifier bonds.
    ///
    /// # Errors
    /// - [`Error::NotInitialized`]: the contract has not been initialized.
    pub fn get_slasher(env: Env) -> Result<Address, Error> {
        storage::slasher(&env)
    }

    // ─── Bond views ───────────────────────────────────────────────────────────

    /// Returns the [`VerifierBond`] record for `verifier`, or `None` if no
    /// bond has ever been posted.
    pub fn get_verifier_bond(env: Env, verifier: Address) -> Option<VerifierBond> {
        storage::verifier_bond(&env, &verifier)
    }

    /// Returns the historical [`VerifierBond`] record for `verifier` at `nonce`.
    pub fn get_historical_verifier_bond(
        env: Env,
        verifier: Address,
        nonce: u32,
    ) -> Option<VerifierBond> {
        storage::historical_verifier_bond(&env, &verifier, nonce)
    }

    /// Returns the number of archived bond cycles for `verifier`.
    pub fn get_verifier_bond_nonce(env: Env, verifier: Address) -> u32 {
        storage::verifier_bond_nonce(&env, &verifier)
    }

    /// Returns the current required bond amount. `0` means no bond is required.
    pub fn bond_requirement(env: Env) -> i128 {
        storage::bond_requirement(&env)
    }

    /// Returns the bond withdrawal delay in seconds. `0` means no delay.
    pub fn bond_withdraw_delay(env: Env) -> u64 {
        storage::bond_withdraw_delay(&env)
    }

    // ─── Campaigns ────────────────────────────────────────────────────────────

    /// Creates a new campaign with composable [`CampaignOptions`] and returns its ID.
    ///
    /// Allows combining multisig verifiers, split-payout beneficiaries, per-milestone
    /// due dates, stretch milestones, streaming payouts, minimum donation floor,
    /// approval cooldown, and challenge window in a single atomic call.
    ///
    /// All option validations run before any storage state is mutated.
    #[allow(clippy::too_many_arguments)]
    pub fn create_campaign_with_options(
        env: Env,
        creator: Address,
        beneficiary: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        options: CampaignOptions,
    ) -> Result<u64, Error> {
        Self::ensure_current_schema(&env)?;
        creator.require_auth();

        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }

        let contract = env.current_contract_address();
        let has_split_beneficiaries = !options.beneficiaries.is_empty();
        let effective_beneficiary = if has_split_beneficiaries {
            if options.beneficiaries.len() > MAX_BENEFICIARIES {
                return Err(Error::InvalidBeneficiaries);
            }
            let mut total_bps: u32 = 0;
            for (i, b) in options.beneficiaries.iter().enumerate() {
                if b.to == contract {
                    return Err(Error::Unauthorized);
                }
                if b.bps == 0 {
                    return Err(Error::InvalidBeneficiaries);
                }
                total_bps = total_bps
                    .checked_add(b.bps)
                    .ok_or(Error::InvalidBeneficiaries)?;
                if options.verifiers.contains(&b.to) {
                    return Err(Error::ConflictOfInterest);
                }
                for earlier in options.beneficiaries.iter().take(i) {
                    if earlier.to == b.to {
                        return Err(Error::InvalidBeneficiaries);
                    }
                }
            }
            if total_bps != MAX_RATIO_BPS {
                return Err(Error::InvalidBeneficiaries);
            }
            options.beneficiaries.get(0).unwrap().to
        } else {
            if beneficiary == contract {
                return Err(Error::Unauthorized);
            }
            beneficiary
        };

        if options.min_donation < 0 {
            return Err(Error::InvalidAmount);
        }
        if metadata_uri.is_empty() || metadata_uri.len() > MAX_METADATA_URI_LENGTH {
            return Err(Error::InvalidMetadataUri);
        }
        if options.verifiers.contains(&creator)
            || options.verifiers.contains(&effective_beneficiary)
        {
            return Err(Error::ConflictOfInterest);
        }

        if !storage::is_token_allowed(&env, &token) {
            return Err(Error::TokenNotAllowed);
        }

        if options.verifiers.is_empty()
            || options.threshold == 0
            || options.threshold > options.verifiers.len()
        {
            return Err(Error::InvalidThreshold);
        }

        let mut seen = Vec::new(&env);
        for v in options.verifiers.iter() {
            if seen.contains(&v) {
                return Err(Error::DuplicateVerifier);
            }
            if v == contract || !storage::is_verifier(&env, &v) {
                return Err(Error::NotVerifier);
            }
            seen.push_back(v);
        }

        if deadline <= env.ledger().timestamp() {
            return Err(Error::DeadlineInPast);
        }

        Self::validate_milestones(&milestones)?;
        let has_stretch = !options.stretch_milestones.is_empty();
        let all_milestones = if has_stretch {
            let mut combined = milestones;
            for amount in options.stretch_milestones.iter() {
                combined.push_back(amount);
            }
            combined
        } else {
            milestones
        };
        let goal = Self::validate_milestones(&all_milestones)?;

        if !options.due_dates.is_empty() {
            if options.due_dates.len() != all_milestones.len() {
                return Err(Error::InvalidMilestones);
            }
            Self::validate_milestone_due_dates(&env, deadline, &options.due_dates)?;
        }

        if !options.stream_days.is_empty() && options.stream_days.len() != all_milestones.len() {
            return Err(Error::InvalidStream);
        }

        if options.challenge_window > MAX_CHALLENGE_WINDOW {
            return Err(Error::InvalidChallengeWindow);
        }

        // All validations passed; mutate storage atomically.
        storage::bump_instance(&env);
        let id = storage::next_campaign_id(&env);
        let primary_verifier = options.verifiers.get(0).unwrap();
        let campaign = Campaign {
            id,
            creator: creator.clone(),
            beneficiary: effective_beneficiary,
            verifier: primary_verifier,
            token,
            kind,
            metadata_uri,
            goal,
            deadline,
            milestones: all_milestones,
            milestones_released: 0,
            raised: 0,
            released: 0,
            status: CampaignStatus::Active,
            emergency_advance: 0,
            verifiers: options.verifiers,
            threshold: options.threshold,
            deadline_extended: false,
            min_donation: options.min_donation,
            verifier_reassignments: 0,
            approval_cooldown: options.approval_cooldown,
            last_approval_time: 0,
        };
        storage::create_campaign(&env, &campaign);
        storage::set_campaign_start(&env, id, env.ledger().timestamp());
        if options.beneficiaries.len() > 1 {
            storage::set_beneficiaries(&env, id, &options.beneficiaries);
        }
        if !options.due_dates.is_empty() {
            storage::set_milestone_due_dates(&env, id, &options.due_dates, deadline);
        }
        if has_stretch {
            storage::set_stretch_count(&env, id, options.stretch_milestones.len());
        }
        if options.stream_days.iter().any(|days| days > 0) {
            storage::set_milestone_stream_days(&env, id, &options.stream_days);
        }
        if options.challenge_window > 0 {
            storage::set_challenge_window(&env, id, options.challenge_window);
        }
        Self::open_verifier_assignments(&env, &campaign.verifiers);
        Self::bump_all_verifiers(&env, &campaign.verifiers, |s| s.campaigns_assigned += 1);

        CampaignCreated {
            campaign_id: id,
            creator,
            beneficiary: campaign.beneficiary,
            verifier: campaign.verifier,
            kind,
            goal,
            deadline,
            min_donation: options.min_donation,
        }
        .publish(&env);
        Ok(id)
    }

    fn default_campaign_options(
        env: &Env,
        verifiers: Vec<Address>,
        threshold: u32,
    ) -> CampaignOptions {
        CampaignOptions {
            verifiers,
            threshold,
            beneficiaries: Vec::new(env),
            due_dates: Vec::new(env),
            stretch_milestones: Vec::new(env),
            stream_days: Vec::new(env),
            min_donation: 0,
            approval_cooldown: 0,
            challenge_window: 0,
        }
    }

    /// Creates a new campaign and returns its ID.
    ///
    /// `creator` must authorise the call. `verifier` must be a registered
    /// verifier. `token` must be on the admin approved allowlist.
    /// `deadline` must be in the future. `milestones` must be
    /// non-empty, have at most [`MAX_MILESTONES`] entries, and every entry
    /// must be positive. The campaign's `goal` is the sum of all milestones.
    /// Emits [`CampaignCreated`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: `beneficiary` is the contract address itself.
    /// - [`Error::InvalidMetadataUri`]: `metadata_uri` is empty or exceeds
    ///   [`MAX_METADATA_URI_LENGTH`] bytes.
    /// - [`Error::ConflictOfInterest`]: `verifier` is equal to `creator` or
    ///   `beneficiary`.
    /// - [`Error::NotVerifier`]: `verifier` is not currently registered.
    /// - [`Error::TokenNotAllowed`]: `token` is not on the admin allowlist.
    /// - [`Error::DeadlineInPast`]: `deadline` is not after the current
    ///   ledger timestamp.
    /// - [`Error::InvalidMilestones`]: `milestones` is empty, exceeds
    ///   [`MAX_MILESTONES`], contains a non-positive value, or the sum
    ///   overflows `i128`.
    pub fn create_campaign(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
    ) -> Result<u64, Error> {
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let options = Self::default_campaign_options(&env, verifiers, 1);
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Creates a new campaign with a minimum donation floor.
    ///
    /// Donations below `min_donation` are rejected by [`donate`], except for
    /// the final donation that reaches or exceeds the remaining goal.
    /// A `min_donation` of 0 imposes no floor.
    ///
    /// # Errors
    /// - [`Error::InvalidAmount`]: `min_donation` is negative.
    /// - All other errors from [`create_campaign`].
    pub fn create_campaign_min_donation(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        min_donation: i128,
    ) -> Result<u64, Error> {
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.min_donation = min_donation;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Creates a new campaign with a minimum gap (cooldown) in seconds between milestone approvals.
    ///
    /// `approval_cooldown` defines the required time that must elapse between consecutive
    /// milestone approvals. A cooldown of `0` imposes no delay between approvals.
    ///
    /// # Errors
    /// All errors from [`create_campaign`].
    pub fn create_campaign_with_cooldown(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        approval_cooldown: u64,
    ) -> Result<u64, Error> {
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.approval_cooldown = approval_cooldown;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Creates a new campaign with multiple verifiers, an approval threshold, and a token.
    ///
    /// `threshold` verifier approvals are required before any milestone can be
    /// released. `threshold` must be between 1 and `verifiers.len()` inclusive.
    /// Every entry in `verifiers` must be currently registered and distinct.
    /// `token` must be on the admin approved allowlist.
    ///
    /// # Errors
    /// - [`Error::TokenNotAllowed`]: `token` is not on the allowlist.
    /// - [`Error::InvalidThreshold`]: `threshold` is 0 or exceeds `verifiers.len()`.
    /// - [`Error::DuplicateVerifier`]: `verifiers` contains duplicate addresses.
    /// - [`Error::NotVerifier`]: an address in `verifiers` is not registered.
    /// - All other errors from [`create_campaign`].
    pub fn create_multisig_campaign(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifiers: Vec<Address>,
        threshold: u32,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
    ) -> Result<u64, Error> {
        let options = Self::default_campaign_options(&env, verifiers, threshold);
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Creates a campaign with per-milestone due dates.
    ///
    /// # Errors
    /// - [`Error::InvalidMilestones`]: `milestone_due_dates` length does not match
    ///   `milestones` length, due dates are not strictly monotonically increasing,
    ///   or a due date exceeds `deadline`.
    /// - [`Error::DeadlineInPast`]: a milestone due date is not in the future.
    pub fn create_campaign_with_due_dates(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        milestone_due_dates: Vec<u64>,
    ) -> Result<u64, Error> {
        if milestone_due_dates.len() != milestones.len() {
            return Err(Error::InvalidMilestones);
        }
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.due_dates = milestone_due_dates;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Creates a campaign whose payouts are split across several beneficiaries
    /// and returns its ID (Issue #116).
    ///
    /// `beneficiaries` lists each recipient with a share in basis points; the
    /// shares must sum to 10,000, be positive and name distinct addresses, and
    /// the verifier cannot be one of them. Each payout (milestone or emergency
    /// advance) gives every beneficiary `amount * bps / 10_000`, rounded down,
    /// with the rounding dust going to the first beneficiary, and emits
    /// [`BeneficiaryPaid`] per recipient. With a single beneficiary this is
    /// the same as [`create_campaign`]. Other arguments and errors are those of
    /// [`create_campaign`].
    ///
    /// # Errors
    /// - [`Error::InvalidBeneficiaries`]: the list is empty, longer than
    ///   [`MAX_BENEFICIARIES`], has a zero share, repeats an address, or its
    ///   shares do not sum to 10,000.
    /// - [`Error::ConflictOfInterest`]: the verifier is one of the beneficiaries.
    pub fn create_campaign_beneficiaries(
        env: Env,
        creator: Address,
        beneficiaries: Vec<Beneficiary>,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
    ) -> Result<u64, Error> {
        if beneficiaries.is_empty() {
            return Err(Error::InvalidBeneficiaries);
        }
        let primary = beneficiaries.get(0).unwrap().to;
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.beneficiaries = beneficiaries;
        Self::create_campaign_with_options(
            env,
            creator,
            primary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Returns the beneficiaries of `campaign_id`: the split list, or the single
    /// beneficiary with 10,000 bps for an ordinary campaign.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn get_beneficiaries(env: Env, campaign_id: u64) -> Result<Vec<Beneficiary>, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(
            storage::beneficiaries(&env, campaign_id).unwrap_or_else(|| {
                let mut single = Vec::new(&env);
                single.push_back(Beneficiary {
                    to: campaign.beneficiary,
                    bps: MAX_RATIO_BPS,
                });
                single
            }),
        )
    }

    /// Creates a campaign with optional stretch milestones and returns its ID.
    ///
    /// The stretch milestones are appended after the base `milestones` and the
    /// campaign's `goal` is the sum of both, so donations are accepted past the
    /// base goal only up to the stretch total. Stretch milestones are approved
    /// in order like any other milestone. Campaigns that do not reach the
    /// stretch refund pro rata as usual. With an empty `stretch_milestones`
    /// this behaves exactly like [`create_campaign`].
    ///
    /// # Errors
    /// Same as [`create_campaign`]. The combined milestone list must not exceed
    /// [`MAX_MILESTONES`].
    pub fn create_campaign_with_stretch(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        stretch_milestones: Vec<i128>,
    ) -> Result<u64, Error> {
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.stretch_milestones = stretch_milestones;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Returns how many of `campaign_id`'s trailing milestones are stretch milestones.
    pub fn stretch_milestone_count(env: Env, campaign_id: u64) -> u32 {
        storage::stretch_count(&env, campaign_id)
    }

    /// Creates a campaign whose milestone approvals wait out a challenge window
    /// and returns its ID (Issue #115).
    ///
    /// With `challenge_window` seconds above zero, an approval that reaches the
    /// verifier threshold does not pay out. It becomes a pending proposal that
    /// anyone can [`finalize_milestone`] once the window has passed, and that
    /// the admin, or donors holding [`BLOCK_QUORUM_BPS`] of `raised`, can
    /// [`block_milestone`] meanwhile. A window of `0` is the normal immediate
    /// behaviour. Other arguments and errors are those of [`create_campaign`].
    ///
    /// # Errors
    /// - [`Error::InvalidChallengeWindow`]: `challenge_window` exceeds
    ///   [`MAX_CHALLENGE_WINDOW`].
    pub fn create_campaign_challenge_window(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        challenge_window: u64,
    ) -> Result<u64, Error> {
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.challenge_window = challenge_window;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Proposes the next milestone's approval on a campaign with a challenge
    /// window (Issue #115). Same checks and effect as
    /// [`approve_milestone_multisig`], except that when the threshold is
    /// reached the funds stay in escrow until [`finalize_milestone`]. Returns
    /// `0` because nothing is paid yet. Emits [`MilestoneProposed`].
    ///
    /// # Errors
    /// - [`Error::NoChallengeWindow`]: the campaign pays out immediately.
    /// - [`Error::ProposalPending`]: an earlier proposal is still waiting.
    /// - Otherwise the errors of [`approve_milestone_multisig`].
    pub fn propose_milestone_approval(
        env: Env,
        campaign_id: u64,
        verifier: Address,
        proof_uri: String,
    ) -> Result<i128, Error> {
        if storage::challenge_window(&env, campaign_id) == 0 {
            return Err(Error::NoChallengeWindow);
        }
        Self::internal_approve_milestone(&env, campaign_id, verifier, proof_uri)
    }

    /// Pays out a proposed milestone once its challenge window has passed
    /// (Issue #115). Anyone may call it. Returns the milestone amount and emits
    /// [`MilestoneFinalized`] and [`MilestoneReleased`].
    ///
    /// # Errors
    /// - [`Error::NoProposal`]: nothing is pending for the campaign.
    /// - [`Error::WindowNotElapsed`]: the challenge window is still open.
    /// - Otherwise the funding and status errors of a normal release.
    pub fn finalize_milestone(env: Env, campaign_id: u64) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        let campaign = storage::campaign(&env, campaign_id)?;
        if campaign.verifiers.iter().any(|verifier| !storage::is_verifier(&env, &verifier)) {
            return Err(Error::NotVerifier);
        }
        let pending = storage::pending_approval(&env, campaign_id).ok_or(Error::NoProposal)?;
        if env.ledger().timestamp() < pending.ready_at {
            return Err(Error::WindowNotElapsed);
        }
        Self::ensure_open(&env, &campaign)?;
        let milestone_amount = campaign
            .milestones
            .get(pending.index)
            .ok_or(Error::NoMilestonesLeft)?;

        storage::remove_pending_approval(&env, campaign_id);
        MilestoneFinalized {
            campaign_id,
            index: pending.index,
        }
        .publish(&env);
        Self::release_milestone(
            &env,
            campaign,
            pending.index,
            milestone_amount,
            pending.proof_uri,
        )
    }

    /// Blocks a proposed approval during its challenge window (Issue #115).
    ///
    /// The admin blocks it alone. A donor adds their contribution to the block
    /// votes, once per proposal, and the proposal is blocked when the votes
    /// reach [`BLOCK_QUORUM_BPS`] of `raised`. A blocked approval returns to
    /// pending: its approvals are cleared so the verifier can propose it again.
    /// Returns `true` if this call blocked it. Emits [`MilestoneBlocked`].
    ///
    /// # Errors
    /// - [`Error::NoProposal`]: nothing is pending for the campaign.
    /// - [`Error::WindowClosed`]: the challenge window has already passed.
    /// - [`Error::AlreadyChallenged`]: this donor already voted on this proposal.
    /// - [`Error::NothingToRefund`]: the caller is neither the admin nor a donor.
    pub fn block_milestone(env: Env, caller: Address, campaign_id: u64) -> Result<bool, Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        let campaign = storage::campaign(&env, campaign_id)?;
        let mut pending = storage::pending_approval(&env, campaign_id).ok_or(Error::NoProposal)?;
        if env.ledger().timestamp() >= pending.ready_at {
            return Err(Error::WindowClosed);
        }

        let blocked = if caller == storage::admin(&env)? {
            true
        } else {
            if storage::has_block_vote(&env, campaign_id, pending.nonce, &caller) {
                return Err(Error::AlreadyChallenged);
            }
            let weight = Self::donor_voting_weight(&env, campaign_id, &caller);
            if weight <= 0 {
                return Err(Error::NothingToRefund);
            }
            storage::set_block_vote(&env, campaign_id, pending.nonce, &caller);
            pending.block_weight = pending
                .block_weight
                .checked_add(weight)
                .ok_or(Error::InvalidAmount)?;
            let lhs = pending
                .block_weight
                .checked_mul(BPS_DENOM)
                .ok_or(Error::InvalidAmount)?;
            let rhs = pending
                .raised_snapshot
                .checked_mul(BLOCK_QUORUM_BPS)
                .ok_or(Error::InvalidAmount)?;
            if lhs >= rhs {
                true
            } else {
                storage::save_pending_approval(&env, campaign_id, &pending);
                false
            }
        };

        if blocked {
            storage::remove_pending_approval(&env, campaign_id);
            storage::save_milestone_approvals(&env, campaign_id, pending.index, &Vec::new(&env));
            storage::save_milestone_approval_proofs(
                &env,
                campaign_id,
                pending.index,
                &Vec::new(&env),
            );
            MilestoneBlocked {
                campaign_id,
                index: pending.index,
                by: caller,
            }
            .publish(&env);
        }
        Ok(blocked)
    }

    /// Returns the proposal waiting for `finalize_milestone`, if any.
    pub fn pending_approval(env: Env, campaign_id: u64) -> Option<PendingApproval> {
        storage::pending_approval(&env, campaign_id)
    }

    /// Returns the campaign's challenge window in seconds (`0` for none).
    pub fn challenge_window(env: Env, campaign_id: u64) -> u64 {
        storage::challenge_window(&env, campaign_id)
    }

    /// Updates the off-chain metadata URI for `campaign_id`.
    ///
    /// Only the campaign's creator may call this, and only before any
    /// donations have been received (`raised == 0`). Emits [`MetadataUpdated`].
    ///
    /// # Errors
    /// - [`Error::MigrationPending`]: contract storage migration is pending.
    /// - [`Error::InvalidMetadataUri`]: `new_metadata_uri` is empty.
    /// - [`Error::UriTooLong`]: `new_metadata_uri` exceeds [`MAX_URI_LENGTH`] bytes.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is not currently active.
    /// - [`Error::CampaignExpired`]: campaign deadline has passed.
    /// - [`Error::DonationsAlreadyStarted`]: campaign has already received donations.
    pub fn update_metadata(
        env: Env,
        campaign_id: u64,
        new_metadata_uri: String,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        let mut campaign = storage::campaign(&env, campaign_id)?;
        campaign.creator.require_auth();
        Self::ensure_open(&env, &campaign)?;

        if new_metadata_uri.is_empty() {
            return Err(Error::InvalidMetadataUri);
        }
        if new_metadata_uri.len() > MAX_URI_LENGTH {
            return Err(Error::UriTooLong);
        }

        if campaign.raised > 0 {
            return Err(Error::DonationsAlreadyStarted);
        }

        let old_uri = campaign.metadata_uri.clone();
        campaign.metadata_uri = new_metadata_uri.clone();
        storage::save_campaign(&env, &campaign);

        MetadataUpdated {
            campaign_id,
            old_uri,
            new_uri: new_metadata_uri,
        }
        .publish(&env);

        Ok(())
    }

    /// Extends an active campaign's deadline to `new_deadline` (at most 30 days).
    ///
    /// Only the campaign's creator may call this. Extending the deadline also
    /// shifts the due dates of every not-yet-released milestone by the same
    /// delta (clamped to the new deadline); released milestones keep their
    /// historical dates (#340). An extension can be
    /// granted at most once per campaign, and only while the campaign is
    /// active and before the current deadline has elapsed. Emits
    /// [`CampaignExtended`].
    ///
    /// # Errors
    /// - [`Error::MigrationPending`]: contract storage migration is pending.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    /// - [`Error::CampaignExpired`]: current deadline has already elapsed.
    /// - [`Error::DeadlineAlreadyExtended`]: campaign has already used its
    ///   one-time extension.
    /// - [`Error::InvalidDeadlineExtension`]: `new_deadline` is not after the
    ///   current deadline or extends it by more than 30 days.
    pub fn extend_deadline(env: Env, campaign_id: u64, new_deadline: u64) -> Result<(), Error> {
        Self::internal_extend_deadline(&env, campaign_id, |current| {
            let max_deadline = current.saturating_add(MAX_DEADLINE_EXTENSION);
            if new_deadline <= current || new_deadline > max_deadline {
                return Err(Error::InvalidDeadlineExtension);
            }
            Ok(new_deadline)
        })
    }

    /// Extends an active campaign's deadline by `additional_seconds` (1 to 30 days).
    ///
    /// Only the campaign's creator may call this. Extending the deadline also
    /// shifts the due dates of every not-yet-released milestone by the same
    /// delta (clamped to the new deadline); released milestones keep their
    /// historical dates (#340). An extension can be
    /// granted at most once per campaign, and only while the campaign is
    /// active and before the current deadline has elapsed. Emits
    /// [`CampaignExtended`].
    ///
    /// # Errors
    /// - [`Error::MigrationPending`]: contract storage migration is pending.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    /// - [`Error::CampaignExpired`]: current deadline has already elapsed.
    /// - [`Error::DeadlineAlreadyExtended`]: campaign has already used its
    ///   one-time extension.
    /// - [`Error::InvalidDeadlineExtension`]: `additional_seconds` is zero,
    ///   exceeds 30 days, or overflows `u64`.
    pub fn extend_deadline_by(
        env: Env,
        campaign_id: u64,
        additional_seconds: u64,
    ) -> Result<(), Error> {
        Self::internal_extend_deadline(&env, campaign_id, |current| {
            if additional_seconds == 0 || additional_seconds > MAX_DEADLINE_EXTENSION {
                return Err(Error::InvalidDeadlineExtension);
            }
            current
                .checked_add(additional_seconds)
                .ok_or(Error::InvalidDeadlineExtension)
        })
    }

    fn internal_extend_deadline(
        env: &Env,
        campaign_id: u64,
        compute_new_deadline: impl FnOnce(u64) -> Result<u64, Error>,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(env)?;
        let mut campaign = storage::campaign(env, campaign_id)?;
        campaign.creator.require_auth();
        Self::ensure_open(env, &campaign)?;

        if campaign.deadline_extended {
            return Err(Error::DeadlineAlreadyExtended);
        }

        let old_deadline = campaign.deadline;
        let new_deadline = compute_new_deadline(old_deadline)?;
        campaign.deadline = new_deadline;
        campaign.deadline_extended = true;
        storage::save_campaign(env, &campaign);
        let delta = new_deadline.saturating_sub(old_deadline);
        storage::shift_remaining_milestone_due_dates(
            env,
            campaign_id,
            campaign.milestones_released,
            delta,
            new_deadline,
        );

        CampaignExtended {
            campaign_id,
            old_deadline,
            new_deadline,
        }
        .publish(env);

        Ok(())
    }

    /// Donates `amount` tokens from `donor` to `campaign_id`.
    ///
    /// Accepts up to the remaining amount needed to reach the campaign goal
    /// (`min(amount, goal - raised)`). Only that accepted amount is transferred
    /// into escrow, and the accepted amount is returned.
    ///
    /// The campaign must be active and not expired. If the campaign is already
    /// fully funded (`raised >= goal`), the call fails with [`Error::GoalExceeded`].
    /// Emits [`Donated`] with the accepted amount.
    ///
    /// # Errors
    /// - [`Error::InvalidAmount`]: `amount` is below [`MIN_DONATION_AMOUNT`].
    /// - [`Error::DonationBelowMinimum`]: `amount` is below the campaign's
    ///   `min_donation` and does not reach the remaining goal.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    /// - [`Error::CampaignExpired`]: campaign deadline has passed.
    /// - [`Error::MilestoneOverdue`]: a milestone is overdue.
    /// - [`Error::GoalExceeded`]: campaign is already fully funded.
    /// - [`Error::TokenTransferFailed`]: transferring `accepted` tokens from
    ///   `donor` failed (e.g. insufficient balance, missing authorization, or
    ///   asset contract restrictions).
    pub fn donate(env: Env, donor: Address, campaign_id: u64, amount: i128) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        if amount < MIN_DONATION_AMOUNT {
            return Err(Error::InvalidAmount);
        }

        let mut campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;
        // #347: swapping verifiers mid-challenge-window would make
        // finalize_milestone accountability ambiguous.
        if storage::pending_approval(&env, campaign_id).is_some() {
            return Err(Error::ProposalPending);
        }

        if campaign.raised >= campaign.goal {
            return Err(Error::GoalExceeded);
        }

        let remaining = campaign.goal - campaign.raised;
        if campaign.min_donation > 0 && amount < campaign.min_donation && amount < remaining {
            return Err(Error::DonationBelowMinimum);
        }

        let accepted = amount.min(remaining);

        Self::transfer_if_positive(
            &env,
            &campaign.token,
            &donor,
            &env.current_contract_address(),
            accepted,
        )?;

        let obligation_before = Self::campaign_obligation(&env, &campaign);
        campaign.raised = campaign
            .raised
            .checked_add(accepted)
            .ok_or(Error::InvalidAmount)?;
        storage::save_campaign(&env, &campaign);
        storage::add_contribution(&env, campaign_id, &donor, accepted);
        Self::sync_active_cancel_vote(&env, campaign_id, &donor, accepted);
        let unmatched = storage::unmatched_donation(&env, campaign_id, &donor);
        storage::set_unmatched_donation(&env, campaign_id, &donor, unmatched + accepted);
        storage::add_campaign_donor(&env, campaign_id, &donor);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        Donated {
            campaign_id,
            donor: donor.clone(),
            amount: accepted,
        }
        .publish(&env);

        Ok(accepted)
    }

    // ─── Sponsor matching ─────────────────────────────────────────────────────

    /// Deposits a sponsor matching pool for `campaign_id`.
    ///
    /// The sponsor pre-funds the pool with `amount` tokens, which also sets the
    /// pool's maximum matching `cap`. For each subsequent call to
    /// [`apply_matching`], the contract matches eligible donations at
    /// `ratio_bps` basis points up to `amount`. `ratio_bps` must be between 1
    /// and 10 000 inclusive, and `amount` must be at least
    /// [`MIN_SPONSOR_POOL`]. Only one pool per sponsor per campaign is allowed.
    /// Emits [`SponsorPoolDeposited`].
    ///
    /// # Errors
    /// - [`Error::Paused`]: the contract is currently paused.
    /// - [`Error::InvalidMatchingConfig`]: `ratio_bps` is 0 or above 10 000, or
    ///   `amount` is non-positive or below [`MIN_SPONSOR_POOL`].
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`] / [`Error::MilestoneOverdue`]: campaign
    ///   is not open.
    /// - [`Error::GoalExceeded`]: campaign is already fully funded.
    /// - [`Error::SponsorPoolExists`]: a pool for this sponsor and campaign
    ///   already exists.
    /// - [`Error::TokenTransferFailed`]: transferring `amount` tokens from
    ///   `sponsor` failed (e.g. insufficient balance, missing authorization, or
    ///   asset contract restrictions).
    pub fn deposit_sponsor_pool(
        env: Env,
        sponsor: Address,
        campaign_id: u64,
        ratio_bps: u32,
        amount: i128,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        sponsor.require_auth();

        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        if ratio_bps == 0 || ratio_bps > MAX_RATIO_BPS {
            return Err(Error::InvalidMatchingConfig);
        }
        if amount <= 0 || amount < MIN_SPONSOR_POOL {
            return Err(Error::InvalidMatchingConfig);
        }

        let campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;

        if campaign.raised >= campaign.goal {
            return Err(Error::GoalExceeded);
        }

        if storage::sponsor_pool(&env, campaign_id, &sponsor).is_some() {
            return Err(Error::SponsorPoolExists);
        }

        Self::transfer_if_positive(
            &env,
            &campaign.token,
            &sponsor,
            &env.current_contract_address(),
            amount,
        )?;

        let obligation_before = Self::campaign_obligation(&env, &campaign);

        let pool = SponsorPool {
            sponsor: sponsor.clone(),
            campaign_id,
            ratio_bps,
            cap: amount,
            deposited: amount,
            remaining: amount,
            matched: 0,
            status: SponsorPoolStatus::Active,
        };
        storage::save_sponsor_pool(&env, &pool);
        storage::add_campaign_sponsor(&env, campaign_id, &sponsor);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        SponsorPoolDeposited {
            campaign_id,
            sponsor,
            amount,
            ratio_bps,
            cap: amount,
        }
        .publish(&env);

        Ok(())
    }

    /// Applies sponsor matching for a donation, crediting matched tokens to
    /// the campaign's raised total.
    ///
    /// Any account may call this. The match is computed as
    /// `min(donation_amount, donor's unmatched donations) * ratio_bps / 10_000`,
    /// so only real donations that were not matched before can be matched. It is
    /// clamped to the pool's cap
    /// headroom, remaining balance, and campaign headroom. Returns the actual
    /// matched amount (may be `0` if the pool is exhausted or the donation is
    /// too small). Emits [`MatchingApplied`] when the matched amount is > 0.
    ///
    /// # Errors
    /// - [`Error::InvalidAmount`]: `donation_amount` is zero or negative, or
    ///   the multiplication overflows.
    /// - [`Error::SponsorPoolNotFound`]: no pool exists for this sponsor and
    ///   campaign.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`] / [`Error::MilestoneOverdue`]: campaign
    ///   is not open.
    pub fn apply_matching(
        env: Env,
        sponsor: Address,
        campaign_id: u64,
        donor: Address,
        donation_amount: i128,
    ) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        if donation_amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut pool =
            storage::sponsor_pool(&env, campaign_id, &sponsor).ok_or(Error::SponsorPoolNotFound)?;
        if pool.status != SponsorPoolStatus::Active {
            return Ok(0);
        }

        let mut campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;

        // Only real, not yet matched donations by `donor` can be matched.
        let unmatched = storage::unmatched_donation(&env, campaign_id, &donor);
        let eligible = donation_amount.min(unmatched);
        if eligible <= 0 {
            return Ok(0);
        }

        let raw_match = eligible
            .checked_mul(pool.ratio_bps as i128)
            .ok_or(Error::InvalidAmount)?
            / 10_000_i128;

        if raw_match <= 0 {
            return Ok(0);
        }

        let cap_remaining = pool.cap - pool.matched;
        let pool_limit = pool.remaining;
        let campaign_headroom = campaign.goal - campaign.raised;

        let matched_amount = raw_match
            .min(cap_remaining)
            .min(pool_limit)
            .min(campaign_headroom);

        if matched_amount <= 0 {
            return Ok(0);
        }

        // Consume the part of the donation that this match covers (rounded up),
        // so the same donation cannot be matched again.
        let consumed = eligible
            .checked_mul(matched_amount)
            .map(|x| (x + raw_match - 1) / raw_match)
            .unwrap_or(eligible)
            .min(eligible);
        storage::set_unmatched_donation(&env, campaign_id, &donor, unmatched - consumed);

        let obligation_before = Self::campaign_obligation(&env, &campaign);
        pool.remaining -= matched_amount;
        pool.matched += matched_amount;
        storage::save_sponsor_pool(&env, &pool);

        campaign.raised += matched_amount;
        storage::save_campaign(&env, &campaign);

        storage::add_contribution(&env, campaign_id, &sponsor, matched_amount);
        storage::add_campaign_donor(&env, campaign_id, &sponsor);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        MatchingApplied {
            campaign_id,
            sponsor: sponsor.clone(),
            donor,
            donation_amount: eligible,
            matched_amount,
        }
        .publish(&env);

        Ok(matched_amount)
    }

    /// Returns the sponsor's unmatched pool balance after the campaign ends.
    ///
    /// Can only be called once the campaign is no longer active (completed,
    /// cancelled, or past its deadline) and the pool has not already been
    /// returned. The remaining pool balance is transferred back to `sponsor`,
    /// `pool.remaining` is set to `0`, and `pool.status` is marked
    /// [`SponsorPoolStatus::Returned`] so historical metrics remain queryable.
    /// Emits [`SponsorPoolReturned`] and returns the amount returned.
    ///
    /// # Errors
    /// - [`Error::SponsorPoolNotFound`]: no pool exists for this sponsor and
    ///   campaign.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::PoolNotReturnable`]: campaign is still active and has not
    ///   yet expired, or the pool has already been returned.
    /// - [`Error::TokenTransferFailed`]: returning `remaining` tokens to
    ///   `sponsor` failed (e.g. asset contract restrictions).
    pub fn return_sponsor_pool(
        env: Env,
        sponsor: Address,
        campaign_id: u64,
    ) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        sponsor.require_auth();

        let mut pool =
            storage::sponsor_pool(&env, campaign_id, &sponsor).ok_or(Error::SponsorPoolNotFound)?;

        if pool.status != SponsorPoolStatus::Active {
            return Err(Error::PoolNotReturnable);
        }

        let campaign = storage::campaign(&env, campaign_id)?;

        let expired = Self::is_expired(&env, &campaign);
        let ended = campaign.status != CampaignStatus::Active || expired;
        if !ended {
            return Err(Error::PoolNotReturnable);
        }

        let obligation_before = Self::campaign_obligation(&env, &campaign);
        let remaining = pool.remaining;
        pool.remaining = 0;
        pool.status = SponsorPoolStatus::Returned;
        storage::save_sponsor_pool(&env, &pool);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        Self::transfer_if_positive(
            &env,
            &campaign.token,
            &env.current_contract_address(),
            &sponsor,
            remaining,
        )?;

        SponsorPoolReturned {
            campaign_id,
            sponsor,
            amount: remaining,
        }
        .publish(&env);

        Ok(remaining)
    }

    // ─── Pledges ──────────────────────────────────────────────────────────────

    /// Records a pledge from `donor` for `campaign_id`.
    ///
    /// A donor creates a pledge for a campaign. The donor must have granted
    /// the Aidline contract a token allowance of at least `pledged_amount`
    /// before calling this. The pledge is recorded persistently and funds are
    /// pulled proportionally when milestones are approved.
    ///
    /// `pledged_amount` must be > 0 and <= `campaign.goal`. The campaign must be
    /// active and not expired. Emits [`PledgeCreated`] and returns the pledge ID.
    ///
    /// # Errors
    /// - [`Error::InvalidPledge`]: `pledged_amount` is zero or negative,
    ///   exceeds `campaign.goal`, or the donor's current token allowance is
    ///   below `pledged_amount`.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`] / [`Error::MilestoneOverdue`]: campaign
    ///   is not open.
    pub fn create_pledge(
        env: Env,
        donor: Address,
        campaign_id: u64,
        pledged_amount: i128,
    ) -> Result<u64, Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }

        if pledged_amount <= 0 {
            return Err(Error::InvalidPledge);
        }

        let campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;

        if pledged_amount > campaign.goal {
            return Err(Error::InvalidPledge);
        }

        // Verify the donor has granted a non-expired, sufficient allowance.
        // Note: SEP-41 `allowance(from, spender)` returns `0` once
        // `live_until_ledger < current_ledger`, so expired allowances are
        // rejected here. SEP-41 does not expose `live_until_ledger` on-chain,
        // so callers must configure expiration past the campaign deadline
        // (documented in `docs/ARCHITECTURE.md`).
        let tok = token::Client::new(&env, &campaign.token);
        let allowance = tok.allowance(&donor, &env.current_contract_address());
        if allowance < pledged_amount {
            return Err(Error::InvalidPledge);
        }

        let pledge_id = storage::next_pledge_id(&env);
        let pledge = Pledge {
            pledge_id,
            donor: donor.clone(),
            campaign_id,
            pledged_amount,
            pulled_amount: 0,
            active: true,
        };
        storage::save_pledge(&env, &pledge);
        let mut campaign_pledges = storage::campaign_pledges(&env, campaign_id);
        campaign_pledges.push_back(pledge_id);
        storage::save_campaign_pledges(&env, campaign_id, &campaign_pledges);

        PledgeCreated {
            pledge_id,
            campaign_id,
            donor,
            pledged_amount,
        }
        .publish(&env);

        Ok(pledge_id)
    }

    /// Creates a campaign whose milestones can release linearly over time and
    /// returns its ID (Issue #117).
    ///
    /// `stream_days` has one entry per milestone. `0` keeps that milestone a
    /// lump sum; a positive value makes its payout vest linearly over that many
    /// days after approval, claimed with [`claim_streamed`]. Other arguments and
    /// errors are those of [`create_campaign`].
    ///
    /// # Errors
    /// - [`Error::InvalidStream`]: `stream_days` and `milestones` differ in length.
    pub fn create_campaign_with_streams(
        env: Env,
        creator: Address,
        beneficiary: Address,
        verifier: Address,
        token: Address,
        kind: CampaignKind,
        metadata_uri: String,
        deadline: u64,
        milestones: Vec<i128>,
        stream_days: Vec<u32>,
    ) -> Result<u64, Error> {
        if stream_days.len() != milestones.len() {
            return Err(Error::InvalidStream);
        }
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(verifier);
        let mut options = Self::default_campaign_options(&env, verifiers, 1);
        options.stream_days = stream_days;
        Self::create_campaign_with_options(
            env,
            creator,
            beneficiary,
            token,
            kind,
            metadata_uri,
            deadline,
            milestones,
            options,
        )
    }

    /// Pays the beneficiary everything that has vested from the campaign's
    /// streamed milestones and not yet been claimed, and returns the amount.
    ///
    /// Only the primary beneficiary may call this, and can do so as often as they
    /// like. For split-payout campaigns where any listed beneficiary may trigger
    /// the claim, use [`claim_streamed_for`]. Emits [`StreamClaimed`].
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::NothingToClaim`]: nothing has vested since the last claim.
    /// - [`Error::TokenTransferFailed`]: transferring vested tokens to the
    ///   beneficiary failed (e.g. asset contract restrictions).
    pub fn claim_streamed(env: Env, campaign_id: u64) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        let campaign = storage::campaign(&env, campaign_id)?;
        campaign.beneficiary.require_auth();
        Self::claim_streamed_inner(&env, &campaign)
    }

    /// Pays the campaign's beneficiaries everything that has vested from its
    /// streamed milestones and not yet been claimed, triggered by any listed
    /// beneficiary `caller`, and returns the amount.
    ///
    /// Emits [`StreamClaimed`].
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::Unauthorized`]: `caller` is not a beneficiary of `campaign_id`.
    /// - [`Error::NothingToClaim`]: nothing has vested since the last claim.
    /// - [`Error::TokenTransferFailed`]: transferring vested tokens to a
    ///   beneficiary failed (e.g. asset contract restrictions).
    pub fn claim_streamed_for(env: Env, caller: Address, campaign_id: u64) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        let campaign = storage::campaign(&env, campaign_id)?;
        let is_beneficiary = match storage::beneficiaries(&env, campaign_id) {
            Some(list) => list.iter().any(|b| b.to == caller),
            None => caller == campaign.beneficiary,
        };
        if !is_beneficiary {
            return Err(Error::Unauthorized);
        }
        Self::claim_streamed_inner(&env, &campaign)
    }

    fn claim_streamed_inner(env: &Env, campaign: &Campaign) -> Result<i128, Error> {
        if storage::is_paused(env) {
            return Err(Error::Paused);
        }
        let campaign_id = campaign.id;
        let obligation_before = Self::campaign_obligation(env, campaign);

        let mut claimable: i128 = 0;
        let mut total_claimed: i128 = 0;
        for index in 0..campaign.milestones_released {
            if let Some(mut stream) = storage::stream(env, campaign_id, index) {
                let due = Self::vested(env, &stream) - stream.claimed;
                if due > 0 {
                    stream.claimed += due;
                    storage::save_stream(env, campaign_id, index, &stream);
                    claimable += due;
                }
                total_claimed += stream.claimed;
            }
        }
        if claimable <= 0 {
            return Err(Error::NothingToClaim);
        }

        Self::pay_streamed_beneficiaries(env, campaign, claimable, total_claimed)?;
        Self::sync_token_obligation(env, campaign, obligation_before);
        StreamClaimed {
            campaign_id,
            amount: claimable,
        }
        .publish(env);
        Ok(claimable)
    }

    /// Votes to cancel a campaign, weighted by the donor's contribution
    /// (Issue #114).
    ///
    /// Each donor votes once while the campaign is `Active`. Once the votes
    /// reach [`CANCEL_VOTE_BPS`] of `raised` and the campaign has made no
    /// progress for [`STALL_PERIOD`], the campaign is cancelled and refunds
    /// open. Returns `true` if this vote cancelled it. Emits [`CancelVoted`],
    /// and [`CampaignCancelled`] when it cancels.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`] / [`Error::CampaignNotActive`]
    /// - [`Error::AlreadyVoted`]: this donor already has a vote on the campaign.
    /// - [`Error::NothingToRefund`]: the donor has no contribution to weigh.
    pub fn vote_cancel(env: Env, donor: Address, campaign_id: u64) -> Result<bool, Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        let mut campaign = storage::campaign(&env, campaign_id)?;
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }
        if storage::cancel_vote(&env, campaign_id, &donor) > 0 {
            return Err(Error::AlreadyVoted);
        }
        let weight = Self::donor_voting_weight(&env, campaign_id, &donor);
        if weight <= 0 {
            return Err(Error::NothingToRefund);
        }

        let total = storage::cancel_vote_total(&env, campaign_id) + weight;
        storage::set_cancel_vote(&env, campaign_id, &donor, weight);
        storage::set_cancel_vote_total(&env, campaign_id, total);
        CancelVoted {
            campaign_id,
            donor: donor.clone(),
            weight,
            total,
        }
        .publish(&env);

        Ok(Self::cancel_by_vote(&env, &mut campaign, Some(&donor)).is_ok())
    }

    /// Withdraws the donor's cancel vote while the campaign is still `Active`.
    /// Emits [`CancelVoteWithdrawn`].
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`] / [`Error::CampaignNotActive`]
    /// - [`Error::NoVote`]: the donor has no vote on this campaign.
    pub fn withdraw_cancel_vote(env: Env, donor: Address, campaign_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        let campaign = storage::campaign(&env, campaign_id)?;
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }
        let weight = storage::cancel_vote(&env, campaign_id, &donor);
        if weight <= 0 {
            return Err(Error::NoVote);
        }

        let total = storage::cancel_vote_total(&env, campaign_id) - weight;
        storage::set_cancel_vote(&env, campaign_id, &donor, 0);
        storage::set_cancel_vote_total(&env, campaign_id, total);
        CancelVoteWithdrawn {
            campaign_id,
            donor,
            weight,
            total,
        }
        .publish(&env);
        Ok(())
    }

    /// Cancels the campaign if its votes already reached the threshold and the
    /// stall period has now passed. Anyone may call it; this is how votes cast
    /// before the stall period ended take effect (Issue #114).
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`] / [`Error::CampaignNotActive`]
    /// - [`Error::NotStalled`]: the stall period has not passed.
    /// - [`Error::VoteThresholdNotReached`]: the votes are below the threshold.
    pub fn execute_vote_cancel(env: Env, campaign_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        let mut campaign = storage::campaign(&env, campaign_id)?;
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }
        Self::cancel_by_vote(&env, &mut campaign, None)
    }

    /// Returns the total weight of cancel votes on `campaign_id`.
    pub fn cancel_vote_weight(env: Env, campaign_id: u64) -> i128 {
        storage::cancel_vote_total(&env, campaign_id)
    }

    /// Cancels an active pledge, marking it inactive.
    ///
    /// Only the donor who made the pledge can cancel it. Milestone pulls and
    /// settlements will skip cancelled pledges without error. Emits [`PledgeCancelled`].
    ///
    /// # Errors
    /// - [`Error::InvalidPledge`]: no pledge with `pledge_id` exists.
    /// - [`Error::Unauthorized`]: caller is not the donor of the pledge.
    /// - [`Error::PledgeAlreadyCancelled`]: the pledge has already been cancelled or is inactive.
    pub fn cancel_pledge(env: Env, donor: Address, pledge_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        storage::bump_instance(&env);

        let mut pledge = storage::pledge(&env, pledge_id).ok_or(Error::InvalidPledge)?;
        if pledge.donor != donor {
            return Err(Error::Unauthorized);
        }
        if !pledge.active {
            return Err(Error::PledgeAlreadyCancelled);
        }

        pledge.active = false;
        storage::save_pledge(&env, &pledge);

        let pledge_ids = storage::campaign_pledges(&env, pledge.campaign_id);
        let mut remaining = Vec::new(&env);
        for id in pledge_ids.iter() {
            if id != pledge_id {
                remaining.push_back(id);
            }
        }
        storage::save_campaign_pledges(&env, pledge.campaign_id, &remaining);

        PledgeCancelled {
            pledge_id,
            campaign_id: pledge.campaign_id,
            donor,
        }
        .publish(&env);

        Ok(())
    }

    /// Releases an emergency fast-track advance for an `Emergency` campaign.
    ///
    /// Only the campaign's registered verifier may call this. Can only be
    /// used once per campaign and only on `Emergency` campaigns. The advance
    /// is capped at 20% of `campaign.goal` and cannot exceed the currently
    /// available escrow (`raised - released`). Emits
    /// [`EmergencyAdvanceReleased`] and returns the amount transferred.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::NotEmergencyCampaign`]: campaign `kind` is not `Emergency`,
    ///   or the campaign has a non-zero challenge window.
    /// - [`Error::NotVerifier`]: the campaign's verifier is no longer
    ///   registered.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`]: campaign
    ///   is not open.
    /// - [`Error::AdvanceAlreadyTaken`]: the fast-track has already been used
    ///   on this campaign.
    /// - [`Error::AdvanceExceedsEscrow`]: no funds are currently in escrow.
    /// - [`Error::InvalidAmount`]: emergency advance cap calculation overflows.
    /// - [`Error::TokenTransferFailed`]: transferring the advance to the
    ///   beneficiary failed (e.g. asset contract restrictions).
    pub fn emergency_fast_track(env: Env, campaign_id: u64) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        let mut campaign = storage::campaign(&env, campaign_id)?;
        campaign.verifier.require_auth();

        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }

        // Only Emergency campaigns without a challenge window may use the fast track.
        if campaign.kind != CampaignKind::Emergency
            || storage::challenge_window(&env, campaign_id) > 0
        {
            return Err(Error::NotEmergencyCampaign);
        }
        if !storage::is_verifier(&env, &campaign.verifier) {
            return Err(Error::NotVerifier);
        }
        Self::ensure_open(&env, &campaign)?;

        // Fast track can only be used once.
        if campaign.emergency_advance > 0 {
            return Err(Error::AdvanceAlreadyTaken);
        }

        // Cap: 20% of goal, rounded down, and never more than milestone 0.
        let m0 = campaign.milestones.get(0).ok_or(Error::NoMilestonesLeft)?;
        let cap = campaign
            .goal
            .checked_mul(EMERGENCY_ADVANCE_BPS)
            .ok_or(Error::InvalidAmount)?
            / BPS_DENOM;
        let cap = cap.min(m0);

        // Available escrow = raised − already released.
        let available = campaign.raised - campaign.released;
        if available <= 0 {
            return Err(Error::AdvanceExceedsEscrow);
        }

        // Advance is the lesser of the 20% cap and available escrow.
        let advance = if available < cap { available } else { cap };

        let fee_bps = storage::platform_fee(&env);
        let treasury = if fee_bps > 0 {
            storage::treasury(&env)
        } else {
            None
        };
        let fee = if fee_bps > 0 && treasury.is_some() {
            advance
                .checked_mul(fee_bps as i128)
                .ok_or(Error::InvalidAmount)?
                / BPS_DENOM
        } else {
            0
        };
        let beneficiary_payout = advance - fee;

        let obligation_before = Self::campaign_obligation(&env, &campaign);
        if beneficiary_payout > 0 {
            Self::pay_beneficiaries(&env, &campaign, beneficiary_payout)?;
        }
        if fee > 0
            && let Some(ref treasury_addr) = treasury
        {
            Self::transfer_if_positive(
                &env,
                &campaign.token,
                &env.current_contract_address(),
                treasury_addr,
                fee,
            )?;
        }

        // Record: gross advance is accounted as both released and emergency_advance.
        campaign.released += advance;
        campaign.emergency_advance = advance;
        storage::save_campaign(&env, &campaign);
        Self::sync_token_obligation(&env, &campaign, obligation_before);

        EmergencyAdvanceReleased {
            campaign_id,
            verifier: campaign.verifier.clone(),
            milestone_index: 0,
            amount: advance,
            fee,
        }
        .publish(&env);

        Ok(advance)
    }

    /// Approves the next milestone for a campaign as `verifier`.
    ///
    /// For single-verifier campaigns, releases the milestone immediately.
    /// For multisig campaigns, records `verifier`'s approval and releases the
    /// milestone once the campaign's `threshold` is met. Returns the scheduled
    /// milestone amount if released, or `0` if more approvals are required.
    /// Emits [`MilestoneApproved`] on each approval, and [`MilestoneReleased`]
    /// when the threshold is reached.
    ///
    /// # Errors
    /// - [`Error::DuplicateApproval`]: `verifier` has already approved this milestone.
    /// - [`Error::NotVerifier`]: `verifier` is not an assigned verifier for this campaign
    ///   or is not currently registered.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`]: campaign is not open.
    /// - [`Error::NoMilestonesLeft`]: all milestones have already been released.
    /// - [`Error::MilestoneNotFunded`]: raised funds insufficient to cover milestone.
    /// - [`Error::TokenTransferFailed`]: transferring the milestone payout or
    ///   platform fee failed (e.g. asset contract restrictions).
    pub fn approve_milestone_multisig(
        env: Env,
        campaign_id: u64,
        verifier: Address,
        proof_uri: String,
    ) -> Result<i128, Error> {
        Self::internal_approve_milestone(&env, campaign_id, verifier, proof_uri)
    }

    /// Approves the next milestone for `campaign_id` and pays it to the
    /// beneficiary.
    ///
    /// In a single-verifier campaign, authorizes on the campaign's registered
    /// verifier and releases the milestone. For multisig campaigns with
    /// `threshold > 1`, callers should use [`approve_milestone_multisig`] to
    /// identify and authorize which verifier is signing.
    ///
    /// # Errors
    /// - [`Error::InvalidProofUri`]: `proof_uri` is empty or exceeds [`MAX_PROOF_URI_LENGTH`] bytes.
    /// - [`Error::Unauthorized`]: campaign has multiple verifiers requiring specific authorization.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::NotVerifier`]: the campaign's verifier is no longer registered.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`]: campaign is not open.
    /// - [`Error::NoMilestonesLeft`]: all milestones have already been released.
    /// - [`Error::MilestoneNotFunded`]: raised funds insufficient to cover the next milestone.
    /// - [`Error::TokenTransferFailed`]: transferring the milestone payout or
    ///   platform fee failed (e.g. asset contract restrictions).
    pub fn approve_milestone(env: Env, campaign_id: u64, proof_uri: String) -> Result<i128, Error> {
        if proof_uri.is_empty() || proof_uri.len() > MAX_PROOF_URI_LENGTH {
            return Err(Error::InvalidProofUri);
        }
        let campaign = storage::campaign(&env, campaign_id)?;
        if campaign.verifiers.len() > 1 && campaign.threshold > 1 {
            return Err(Error::Unauthorized);
        }
        Self::internal_approve_milestone(&env, campaign_id, campaign.verifier.clone(), proof_uri)
    }

    /// Records a verifier's rejection of the next pending milestone with a structured reason code
    /// and an explanatory details URI.
    ///
    /// Only the campaign's registered verifier may call this. Does not move funds or advance
    /// milestone progress. If `reason` corresponds to [`RejectionReason::FraudDetected`] (`2`),
    /// the campaign is immediately cancelled so donors can reclaim unreleased funds.
    /// Emits [`MilestoneRejected`] (and [`CampaignCancelled`] when fraud is reported).
    ///
    /// # Errors
    /// - [`Error::MigrationPending`]: contract storage migration is pending.
    /// - [`Error::UriTooLong`]: `details_uri` exceeds [`MAX_URI_LENGTH`] bytes.
    /// - [`Error::InvalidRejectionReason`]: `reason` is not a valid [`RejectionReason`] code (`1..=4`).
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::NotVerifier`]: the campaign verifier is no longer registered.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`]: campaign is not open.
    /// - [`Error::NoMilestonesLeft`]: all milestones have already been released.
    pub fn reject_milestone(
        env: Env,
        campaign_id: u64,
        reason: u32,
        details_uri: String,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        if details_uri.len() > MAX_URI_LENGTH {
            return Err(Error::UriTooLong);
        }

        let rejection_reason =
            RejectionReason::from_code(reason).ok_or(Error::InvalidRejectionReason)?;

        let mut campaign = storage::campaign(&env, campaign_id)?;
        campaign.verifier.require_auth();

        if !storage::is_verifier(&env, &campaign.verifier) {
            return Err(Error::NotVerifier);
        }

        Self::ensure_open(&env, &campaign)?;

        let index = campaign.milestones_released;
        if index >= campaign.milestones.len() {
            return Err(Error::NoMilestonesLeft);
        }

        MilestoneRejected {
            campaign_id,
            milestone_index: index,
            verifier: campaign.verifier.clone(),
            reason,
            details_uri,
        }
        .publish(&env);

        if rejection_reason == RejectionReason::FraudDetected {
            let verifier = campaign.verifier.clone();
            Self::cancel_campaign_state(&env, &mut campaign, Some(&verifier));
        }

        Ok(())
    }

    fn internal_approve_milestone(
        env: &Env,
        campaign_id: u64,
        verifier: Address,
        proof_uri: String,
    ) -> Result<i128, Error> {
        if proof_uri.is_empty() || proof_uri.len() > MAX_PROOF_URI_LENGTH {
            return Err(Error::InvalidProofUri);
        }
        Self::ensure_current_schema(env)?;
        verifier.require_auth();

        if storage::is_paused(env) {
            return Err(Error::Paused);
        }

        let campaign = storage::campaign(env, campaign_id)?;
        if !campaign.verifiers.contains(&verifier) {
            return Err(Error::NotVerifier);
        }
        if !storage::is_verifier(env, &verifier) {
            return Err(Error::NotVerifier);
        }
        Self::ensure_open(env, &campaign)?;
        if storage::pending_approval(env, campaign_id).is_some() {
            return Err(Error::ProposalPending);
        }

        let index = campaign.milestones_released;
        let milestone_amount = campaign
            .milestones
            .get(index)
            .ok_or(Error::NoMilestonesLeft)?;

        if campaign.approval_cooldown > 0 && campaign.last_approval_time > 0 {
            let earliest_approval = campaign
                .last_approval_time
                .saturating_add(campaign.approval_cooldown);
            if env.ledger().timestamp() < earliest_approval {
                return Err(Error::ApprovalCooldownNotMet);
            }
        }

        let mut approvals = storage::milestone_approvals(env, campaign_id, index);
        if approvals.contains(&verifier) {
            return Err(Error::DuplicateApproval);
        }
        approvals.push_back(verifier.clone());
        storage::save_milestone_approvals(env, campaign_id, index, &approvals);
        let mut proofs = storage::milestone_approval_proofs(env, campaign_id, index);
        proofs.push_back(proof_uri.clone());
        storage::save_milestone_approval_proofs(env, campaign_id, index, &proofs);
        Self::bump_verifier(env, &verifier, |s| s.milestones_approved += 1);

        MilestoneApproved {
            campaign_id,
            milestone_index: index,
            verifier,
            approvals_count: approvals.len(),
            threshold: campaign.threshold,
        }
        .publish(env);

        if approvals.len() < campaign.threshold {
            return Ok(0);
        }

        // With a challenge window the funds do not move yet: the approval waits
        // for `finalize_milestone` and can be blocked in the meantime (#115).
        let window = storage::challenge_window(env, campaign_id);
        if window > 0 {
            let now = env.ledger().timestamp();
            let ready_at = now.saturating_add(window);
            storage::save_pending_approval(
                env,
                campaign_id,
                &PendingApproval {
                    index,
                    proof_uri,
                    proposed_at: now,
                    ready_at,
                    block_weight: 0,
                    raised_snapshot: campaign.raised,
                    nonce: storage::next_proposal_nonce(env, campaign_id),
                },
            );
            MilestoneProposed {
                campaign_id,
                index,
                ready_at,
            }
            .publish(env);
            return Ok(0);
        }

        Self::release_milestone(env, campaign, index, milestone_amount, proof_uri)
    }

    /// Pays out the milestone `index` of `campaign`: pulls pledges, checks the
    /// escrow covers it, pays the beneficiary and the platform fee and advances
    /// the campaign. Shared by immediate approval and `finalize_milestone`.
    fn release_milestone(
        env: &Env,
        mut campaign: Campaign,
        index: u32,
        milestone_amount: i128,
        proof_uri: String,
    ) -> Result<i128, Error> {
        let campaign_id = campaign.id;
        let obligation_before = Self::campaign_obligation(env, &campaign);
        let already_paid = if index == 0 {
            campaign.emergency_advance
        } else {
            0
        };
        let remaining = milestone_amount.saturating_sub(already_paid);
        let total_pledged_pulled = Self::pull_pledges(env, campaign_id, remaining, &mut campaign);

        PledgeSettlement {
            campaign_id,
            milestone_index: index,
            total_pledged_pulled,
        }
        .publish(env);

        let available = campaign.raised - campaign.released;
        if available < remaining {
            return Err(Error::MilestoneNotFunded);
        }

        let fee_bps = storage::platform_fee(env);
        let treasury = if fee_bps > 0 {
            storage::treasury(env)
        } else {
            None
        };
        let fee = if fee_bps > 0 && treasury.is_some() {
            let total_fee = milestone_amount
                .checked_mul(fee_bps as i128)
                .ok_or(Error::InvalidAmount)?
                / BPS_DENOM;
            let advance_fee = if already_paid > 0 {
                already_paid
                    .checked_mul(fee_bps as i128)
                    .ok_or(Error::InvalidAmount)?
                    / BPS_DENOM
            } else {
                0
            };
            total_fee.saturating_sub(advance_fee).min(remaining)
        } else {
            0
        };

        let beneficiary_payout = remaining - fee;
        let mut immediate_beneficiary_payout: i128 = 0;

        if beneficiary_payout > 0 {
            let stream_days = storage::milestone_stream_days(env, campaign_id)
                .and_then(|days| days.get(index))
                .unwrap_or(0);
            if stream_days > 0 {
                // A streamed milestone vests over time instead of paying out
                // now; the funds stay in escrow until claimed (Issue #117).
                storage::save_stream(
                    env,
                    campaign_id,
                    index,
                    &Stream {
                        total: beneficiary_payout,
                        start: env.ledger().timestamp(),
                        duration: stream_days as u64 * 86_400,
                        claimed: 0,
                    },
                );
            } else {
                Self::pay_beneficiaries(env, &campaign, beneficiary_payout)?;
                immediate_beneficiary_payout = beneficiary_payout;
            }
        }

        let mut fee_transferred: i128 = 0;
        if fee > 0
            && let Some(ref treasury_addr) = treasury
        {
            Self::transfer_if_positive(
                env,
                &campaign.token,
                &env.current_contract_address(),
                treasury_addr,
                fee,
            )?;
            fee_transferred = fee;
        }

        let net_transferred = immediate_beneficiary_payout + fee_transferred;

        campaign.released += remaining;
        campaign.milestones_released += 1;
        campaign.last_approval_time = env.ledger().timestamp();
        if campaign.milestones_released == campaign.milestones.len() {
            campaign.status = CampaignStatus::Completed;
            storage::set_campaign_status(env, campaign_id, campaign.status);
            storage::remove_milestone_due_dates(env, campaign_id);
            Self::close_verifier_assignments(env, &campaign.verifiers);
            Self::bump_all_verifiers(env, &campaign.verifiers, |s| s.campaigns_completed += 1);
        }
        storage::save_campaign(env, &campaign);
        Self::sync_token_obligation(env, &campaign, obligation_before);

        let is_completed = campaign.status == CampaignStatus::Completed;
        MilestoneReleased {
            campaign_id,
            index,
            amount: milestone_amount,
            fee,
            net_transferred,
            proof_uri,
            cumulative_released: campaign.released,
            is_completed,
        }
        .publish(env);
        Ok(milestone_amount)
    }

    /// Stops a campaign early so donors can reclaim unreleased funds.
    ///
    /// Only the campaign's creator or the admin may call this. The campaign
    /// must currently be `Active`. Emits [`CampaignCancelled`].
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::Unauthorized`]: caller is neither the creator nor the admin.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    pub fn cancel_campaign(env: Env, caller: Address, campaign_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        let mut campaign = storage::campaign(&env, campaign_id)?;
        if caller != campaign.creator && Self::require_role(&env, &caller, Role::Admin).is_err() {
            return Err(Error::Unauthorized);
        }
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }

        Self::cancel_campaign_state(&env, &mut campaign, Some(&caller));
        Ok(())
    }

    /// Stops a campaign early with an explanatory reason URI so donors and indexers know why.
    ///
    /// Only the campaign's creator or the admin may call this. The campaign must currently
    /// be `Active`. `reason_uri` must not exceed [`MAX_URI_LENGTH`]. Emits [`CampaignCancelledWithReason`].
    ///
    /// # Errors
    /// - [`Error::UriTooLong`]: `reason_uri` exceeds [`MAX_URI_LENGTH`] bytes.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::Unauthorized`]: caller is neither the creator nor the admin.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    pub fn cancel_campaign_with_reason(
        env: Env,
        caller: Address,
        campaign_id: u64,
        reason_uri: String,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        if reason_uri.len() > MAX_URI_LENGTH {
            return Err(Error::UriTooLong);
        }
        caller.require_auth();
        let mut campaign = storage::campaign(&env, campaign_id)?;
        if caller != campaign.creator && Self::require_role(&env, &caller, Role::Admin).is_err() {
            return Err(Error::Unauthorized);
        }
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }

        Self::cancel_campaign_state(&env, &mut campaign, None);

        // #328: report the same unreleased escrow figure `CampaignCancelled`
        // carries so indexers can reconcile either cancellation entry point.
        CampaignCancelledWithReason {
            campaign_id,
            caller,
            reason_uri,
            unreleased_amount: campaign.raised.saturating_sub(campaign.released),
        }
        .publish(&env);
        Ok(())
    }

    /// Prunes a finalized campaign and its associated persistent storage keys
    /// while leaving immutable event logs intact for indexers.
    ///
    /// Anyone may call this once the campaign is either `Completed` or
    /// `Cancelled` with all donor refunds claimed, all vested streamed payouts
    /// claimed, and all sponsor pool balances settled. Emits [`CampaignArchived`].
    ///
    /// # Errors
    /// - [`Error::MigrationPending`]: contract storage migration is pending.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is still `Active` or still has
    ///   unclaimed refunds, unclaimed streams, or unreturned sponsor pool funds.
    pub fn archive_campaign(env: Env, campaign_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        let campaign = storage::campaign(&env, campaign_id)?;

        match campaign.status {
            CampaignStatus::Active | CampaignStatus::Expired => {
                return Err(Error::CampaignNotActive);
            }
            CampaignStatus::Completed => {}
            CampaignStatus::Cancelled => {
                let refund_pool = campaign.raised - campaign.released
                    + storage::slashed_recovery(&env, campaign_id);
                if refund_pool > 0 {
                    let donors = storage::campaign_donors(&env, campaign_id);
                    for donor in donors.iter() {
                        if storage::contribution(&env, campaign_id, &donor) > 0 {
                            return Err(Error::CampaignNotActive);
                        }
                    }
                }
            }
        }

        for index in 0..campaign.milestones_released {
            if let Some(stream) = storage::stream(&env, campaign_id, index)
                && stream.claimed < stream.total
            {
                return Err(Error::CampaignNotActive);
            }
        }

        for sponsor in storage::campaign_sponsors(&env, campaign_id).iter() {
            if let Some(pool) = storage::sponsor_pool(&env, campaign_id, &sponsor)
                && pool.remaining > 0
            {
                return Err(Error::CampaignNotActive);
            }
        }

        storage::remove_campaign_state(&env, &campaign);

        CampaignArchived { campaign_id }.publish(&env);
        Ok(())
    }

    /// Returns the donor's pro rata share of unreleased escrow funds.
    ///
    /// A refund is available when the campaign is cancelled, past its
    /// deadline, or a per-milestone due date has been missed. The refund
    /// amount is `contribution * (raised - released + slashed_recovery) / raised`. After the
    /// transfer the donor's contribution record is zeroed. Emits [`Refunded`]
    /// and returns the amount transferred.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::RefundNotAvailable`]: campaign is still active, not expired,
    ///   and no milestone is overdue.
    /// - [`Error::NothingToRefund`]: `donor` has no recorded contribution.
    /// - [`Error::TokenTransferFailed`]: transferring the refund to `donor`
    ///   failed (e.g. asset contract restrictions).
    pub fn refund(env: Env, donor: Address, campaign_id: u64) -> Result<i128, Error> {
        donor.require_auth();
        Self::execute_refund(&env, &donor, campaign_id)
    }

    /// Triggers a refund on behalf of `donor` by any account.
    ///
    /// Tokens are always transferred to `donor`, never to the caller.
    /// Requires no authorization from `donor`, enabling relayers, NGOs, or
    /// keepers to push refunds to donors without donor transaction fees or interaction.
    /// Emits [`Refunded`] and returns the amount transferred.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::RefundNotAvailable`]: campaign is still active, not expired,
    ///   and no milestone is overdue.
    /// - [`Error::NothingToRefund`]: `donor` has no recorded contribution.
    /// - [`Error::TokenTransferFailed`]: transferring the refund to `donor`
    ///   failed (e.g. asset contract restrictions).
    pub fn refund_for(env: Env, donor: Address, campaign_id: u64) -> Result<i128, Error> {
        Self::execute_refund(&env, &donor, campaign_id)
    }

    fn execute_refund(env: &Env, donor: &Address, campaign_id: u64) -> Result<i128, Error> {
        let (campaign, amount) = Self::take_refund(env, donor, campaign_id)?;

        Self::transfer_if_positive(
            env,
            &campaign.token,
            &env.current_contract_address(),
            donor,
            amount,
        )?;

        Refunded {
            campaign_id,
            donor: donor.clone(),
            amount,
        }
        .publish(env);
        Ok(amount)
    }

    /// Checks refund eligibility, zeroes `donor`'s contribution and returns the
    /// campaign with the refund amount, without moving any tokens.
    fn take_refund(
        env: &Env,
        donor: &Address,
        campaign_id: u64,
    ) -> Result<(Campaign, i128), Error> {
        Self::ensure_current_schema(env)?;
        let mut campaign = storage::campaign(env, campaign_id)?;
        let obligation_before = Self::campaign_obligation(env, &campaign);

        let expired = Self::is_expired(env, &campaign);
        let ended = campaign.status == CampaignStatus::Cancelled || expired;

        if !ended {
            // Only an open campaign needs its due dates read.
            if !Self::is_overdue(env, &campaign) {
                return Err(Error::RefundNotAvailable);
            }
            Self::cancel_campaign_state(env, &mut campaign, Some(&env.current_contract_address()));
        } else if expired && Self::settle_streams(env, &mut campaign) {
            // A campaign that expired was never cancelled, so its streams are
            // settled the first time a refund is taken (Issue #117). Every
            // cancellation path settles them already.
            storage::save_campaign(env, &campaign);
        }

        let contributed = storage::contribution(env, campaign_id, donor);
        if contributed == 0 {
            return Err(Error::NothingToRefund);
        }

        if campaign.raised == 0 {
            return Err(Error::InvalidAmount);
        }

        let pool =
            campaign.raised - campaign.released + storage::slashed_recovery(env, campaign_id);
        let numerator = contributed.checked_mul(pool).ok_or(Error::InvalidAmount)?;
        let amount = numerator / campaign.raised;

        storage::set_contribution(env, campaign_id, donor, 0);
        storage::set_unmatched_donation(env, campaign_id, donor, 0);
        storage::set_cancel_vote(env, campaign_id, donor, 0);
        if amount > 0 {
            let refunded = storage::total_refunded(env, campaign_id);
            storage::set_total_refunded(env, campaign_id, refunded + amount);
        }
        Self::sync_token_obligation(env, &campaign, obligation_before);
        Ok((campaign, amount))
    }

    /// Rolls `donor`'s refund from `from_campaign` into `to_campaign` in one call.
    ///
    /// The amount is computed exactly like [`refund`] and then donated to the
    /// target with the same limits as [`donate`], but the tokens never leave the
    /// contract. Requires auth from `donor`. Emits [`Refunded`] for the source and
    /// [`Donated`] for the target.
    ///
    /// Partial rollovers are not supported: if the refund is larger than the
    /// target's remaining goal the call fails with [`Error::GoalExceeded`] and the
    /// donor can claim a normal refund instead. A donor's contribution is zeroed
    /// by the rollover, so it cannot be rolled over twice or refunded afterwards.
    ///
    /// # Errors
    /// - [`Error::Paused`]: the contract is paused.
    /// - [`Error::SameCampaign`]: `from_campaign == to_campaign`.
    /// - [`Error::CampaignNotFound`]: either campaign does not exist.
    /// - [`Error::CampaignNotActive`] / [`Error::CampaignExpired`] /
    ///   [`Error::MilestoneOverdue`]: the target is not open.
    /// - [`Error::RefundNotAvailable`] / [`Error::NothingToRefund`]: as for [`refund`].
    /// - [`Error::TokenMismatch`]: the campaigns use different tokens.
    /// - [`Error::InvalidAmount`]: the refund amount is zero.
    /// - [`Error::GoalExceeded`]: the refund would pass the target's goal.
    /// - [`Error::DonationBelowMinimum`]: the refund is below the target's minimum donation.
    pub fn rollover_refund(
        env: Env,
        donor: Address,
        from_campaign: u64,
        to_campaign: u64,
    ) -> Result<i128, Error> {
        Self::ensure_current_schema(&env)?;
        donor.require_auth();
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        if from_campaign == to_campaign {
            return Err(Error::SameCampaign);
        }

        let mut target = storage::campaign(&env, to_campaign)?;
        Self::ensure_open(&env, &target)?;
        let target_obligation_before = Self::campaign_obligation(&env, &target);

        let (source, amount) = Self::take_refund(&env, &donor, from_campaign)?;
        if source.token != target.token {
            return Err(Error::TokenMismatch);
        }
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let remaining = target.goal - target.raised;
        if amount > remaining {
            return Err(Error::GoalExceeded);
        }
        if target.min_donation > 0 && amount < target.min_donation && amount < remaining {
            return Err(Error::DonationBelowMinimum);
        }

        target.raised += amount;
        storage::save_campaign(&env, &target);
        storage::add_contribution(&env, to_campaign, &donor, amount);
        Self::sync_active_cancel_vote(&env, to_campaign, &donor, amount);
        let unmatched = storage::unmatched_donation(&env, to_campaign, &donor);
        storage::set_unmatched_donation(&env, to_campaign, &donor, unmatched + amount);
        storage::add_campaign_donor(&env, to_campaign, &donor);
        Self::sync_token_obligation(&env, &target, target_obligation_before);

        Refunded {
            campaign_id: from_campaign,
            donor: donor.clone(),
            amount,
        }
        .publish(&env);
        Donated {
            campaign_id: to_campaign,
            donor,
            amount,
        }
        .publish(&env);
        Ok(amount)
    }

    // ─── Issue #4: Verifier reassignment ──────────────────────────────────────

    /// Reassigns an active campaign's verifier to `new_verifier`.
    ///
    /// Only the admin may call this. The campaign must be `Active` and not
    /// expired. `new_verifier` must be a currently registered verifier. This
    /// unblocks campaigns whose original verifier was removed. Emits
    /// [`VerifierReassigned`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    /// - [`Error::CampaignNotActive`]: campaign is not in `Active` status.
    /// - [`Error::CampaignExpired`]: campaign deadline has passed.
    /// - [`Error::VerifierCannotBeBeneficiary`]: `new_verifier` is the campaign's beneficiary.
    /// - [`Error::NotVerifier`]: `new_verifier` is not currently registered.
    /// - [`Error::ConflictOfInterest`]: `new_verifier` is the campaign's creator.
    pub fn reassign_verifier(
        env: Env,
        campaign_id: u64,
        new_verifier: Address,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        if storage::is_timelock_enforced(&env) { return Err(Error::Unauthorized); }
        Self::reassign_verifier_impl(env, campaign_id, new_verifier)
    }

    fn reassign_verifier_impl(
        env: Env,
        campaign_id: u64,
        new_verifier: Address,
    ) -> Result<(), Error> {
        let mut campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;

        // #345: never silently rewrite a multisig set to one verifier.
        if campaign.verifiers.len() > 1 {
            return Err(Error::InvalidThreshold);
        }

        if campaign.verifier_reassignments >= MAX_VERIFIER_REASSIGNMENTS {
            return Err(Error::MaxVerifierReassignmentsExceeded);
        }

        if new_verifier == campaign.beneficiary {
            return Err(Error::VerifierCannotBeBeneficiary);
        }

        if new_verifier == env.current_contract_address()
            || !storage::is_verifier(&env, &new_verifier)
        {
            return Err(Error::NotVerifier);
        }

        if new_verifier == campaign.creator {
            return Err(Error::ConflictOfInterest);
        }

        let old_verifier = campaign.verifier.clone();
        // The campaign moves from the old verifiers' bonds to the new one's.
        Self::close_verifier_assignments(&env, &campaign.verifiers);
        campaign.verifier = new_verifier.clone();
        let mut verifiers = Vec::new(&env);
        verifiers.push_back(new_verifier.clone());
        campaign.verifiers = verifiers;
        campaign.threshold = 1;
        campaign.verifier_reassignments += 1;
        // #346: reset partial approvals and proof URIs for the current
        // (still unreleased) milestone so a replaced verifier cannot leave
        // stale sign-off behind. Completed milestones keep their history.
        let current_milestone = campaign.milestones_released;
        storage::save_milestone_approvals(&env, campaign_id, current_milestone, &Vec::new(&env));
        storage::save_milestone_approval_proofs(
            &env,
            campaign_id,
            current_milestone,
            &Vec::new(&env),
        );
        storage::save_campaign(&env, &campaign);
        Self::open_verifier_assignments(&env, &campaign.verifiers);
        // Only the new verifier is assigned now; the old one keeps the record
        // of the campaign they held (Issue #119).
        Self::bump_verifier(&env, &new_verifier, |s| s.campaigns_assigned += 1);

        VerifierReassigned {
            campaign_id,
            old_verifier,
            new_verifier,
        }
        .publish(&env);

        Ok(())
    }

    /// Replaces the primary beneficiary of an active campaign (e.g. when a
    /// beneficiary wallet is compromised or loses its signing keys).
    fn update_beneficiary_impl(
        env: &Env,
        campaign_id: u64,
        new_beneficiary: Address,
    ) -> Result<(), Error> {
        let mut campaign = storage::campaign(env, campaign_id)?;
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }
        if new_beneficiary == env.current_contract_address() {
            return Err(Error::Unauthorized);
        }
        if campaign.verifiers.contains(&new_beneficiary) {
            return Err(Error::ConflictOfInterest);
        }

        let old_beneficiary = campaign.beneficiary.clone();
        if let Some(list) = storage::beneficiaries(env, campaign_id) {
            let mut updated = Vec::new(env);
            for mut b in list.iter() {
                if b.to == old_beneficiary {
                    b.to = new_beneficiary.clone();
                } else if b.to == new_beneficiary {
                    return Err(Error::InvalidBeneficiaries);
                }
                updated.push_back(b);
            }
            storage::set_beneficiaries(env, campaign_id, &updated);
        }

        campaign.beneficiary = new_beneficiary.clone();
        storage::save_campaign(env, &campaign);

        BeneficiaryUpdated {
            campaign_id,
            old_beneficiary,
            new_beneficiary,
        }
        .publish(env);

        Ok(())
    }

    /// Replaces exactly one verifier inside a multisig campaign's verifier
    /// set while preserving the threshold (#345).
    ///
    /// Only the admin may call this. `old_verifier` must be part of
    /// `campaign.verifiers`; every other verifier, the set size and
    /// `campaign.threshold` stay intact, so a 2-of-3 campaign remains 2-of-3.
    /// Assignment bookkeeping and verifier stats are updated for the swapped
    /// pair only. Emits [`VerifierReassigned`].
    ///
    /// # Errors
    /// - [`Error::Unauthorized`]: caller is not the admin.
    /// - [`Error::CampaignNotFound`] / [`Error::CampaignNotActive`] /
    ///   [`Error::CampaignExpired`]: campaign missing or not open.
    /// - [`Error::MaxVerifierReassignmentsExceeded`]: budget exhausted.
    /// - [`Error::InvalidThreshold`]: campaign is single-verifier.
    /// - [`Error::NotVerifier`]: `old_verifier` absent, or `new_verifier`
    ///   unregistered / the contract address.
    /// - [`Error::VerifierCannotBeBeneficiary`] / [`Error::ConflictOfInterest`]:
    ///   `new_verifier` is the beneficiary or creator.
    pub fn reassign_multisig_verifier(
        env: Env,
        campaign_id: u64,
        old_verifier: Address,
        new_verifier: Address,
    ) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        Self::reassign_multisig_verifier_impl(&env, campaign_id, old_verifier, new_verifier)
    }
    fn reassign_multisig_verifier_impl(
        env: &Env,
        campaign_id: u64,
        old_verifier: Address,
        new_verifier: Address,
    ) -> Result<(), Error> {
        let mut campaign = storage::campaign(&env, campaign_id)?;
        Self::ensure_open(&env, &campaign)?;
        if campaign.verifier_reassignments >= MAX_VERIFIER_REASSIGNMENTS {
            return Err(Error::MaxVerifierReassignmentsExceeded);
        }
        if campaign.verifiers.len() <= 1 {
            return Err(Error::InvalidThreshold);
        }
        if !campaign.verifiers.contains(&old_verifier) {
            return Err(Error::NotVerifier);
        }
        if new_verifier == campaign.beneficiary {
            return Err(Error::VerifierCannotBeBeneficiary);
        }
        if new_verifier == env.current_contract_address()
            || !storage::is_verifier(&env, &new_verifier)
        {
            return Err(Error::NotVerifier);
        }
        if new_verifier == campaign.creator {
            return Err(Error::ConflictOfInterest);
        }
        Self::close_verifier_assignments(&env, &campaign.verifiers);
        let mut swapped = Vec::new(&env);
        for who in campaign.verifiers.iter() {
            if who == old_verifier {
                swapped.push_back(new_verifier.clone());
            } else {
                swapped.push_back(who);
            }
        }
        campaign.verifier = new_verifier.clone();
        campaign.verifiers = swapped;
        campaign.verifier_reassignments += 1;
        storage::save_campaign(&env, &campaign);
        Self::open_verifier_assignments(&env, &campaign.verifiers);
        Self::bump_verifier(&env, &new_verifier, |stats| stats.campaigns_assigned += 1);
        VerifierReassigned {
            campaign_id,
            old_verifier,
            new_verifier,
        }
        .publish(&env);
        Ok(())
    }
    // ─── Timelock (issue #113) ────────────────────────────────────────────────

    /// Permanently requires sensitive admin changes to pass through the timelock.
    pub fn enable_timelock(env: Env) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::set_timelock_enforced(&env, true);
        Ok(())
    }

    /// Queues a sensitive admin `action` and returns its id.
    ///
    /// Only the admin may call this, except that queueing a slash needs the
    /// slasher. The action can be executed by anyone once
    /// [`TIMELOCK_DELAY`] seconds have passed, and stays executable for
    /// [`TIMELOCK_GRACE_PERIOD`] seconds after that. Emits [`ActionQueued`].
    pub fn queue_action(env: Env, caller: Address, action: TimelockedAction) -> Result<u64, Error> {
        Self::ensure_current_schema(&env)?;
        caller.require_auth();
        // #339: authorize the same principals the direct paths use — the
        // slasher OR a Role::Slasher holder for slash actions, and the admin
        // OR a Role::Admin holder for every other timelocked action.
        match &action {
            TimelockedAction::SlashVerifier(_, campaign_id, slash_amount) => {
                let slasher = storage::slasher(&env)?;
                if caller != slasher && !storage::has_role(&env, Role::Slasher, &caller) {
                    return Err(Error::Unauthorized);
                }
                if *slash_amount <= 0 { return Err(Error::InvalidAmount); }
                storage::campaign(&env, *campaign_id)?;
            }
            TimelockedAction::SetBondRequirement(amount) if *amount < 0 => return Err(Error::InvalidAmount),
            TimelockedAction::SetBondWithdrawDelay(delay) if *delay > MAX_BOND_WITHDRAW_DELAY => return Err(Error::InvalidAmount),
            TimelockedAction::ReassignVerifier(campaign_id, verifier) => {
                let admin = storage::admin(&env)?;
                if caller != admin && !storage::has_role(&env, Role::Admin, &caller) { return Err(Error::Unauthorized); }
                storage::campaign(&env, *campaign_id)?;
                if !storage::is_verifier(&env, verifier) { return Err(Error::NotVerifier); }
            }
            _ => {
                let admin = storage::admin(&env)?;
                if caller != admin && !storage::has_role(&env, Role::Admin, &caller) {
                    return Err(Error::Unauthorized);
                }
            }
        }
        let action_id = storage::next_action_id(&env);
        let eta = env.ledger().timestamp() + TIMELOCK_DELAY;
        storage::save_queued_action(&env, action_id, &QueuedAction { action, eta });
        ActionQueued { action_id, eta }.publish(&env);
        Ok(action_id)
    }
    /// Cancels a queued action before it is executed.
    ///
    /// Only the admin may call this. Emits [`ActionCancelled`].
    ///
    /// # Errors
    /// - [`Error::ActionNotFound`]: no queued action with `action_id` exists.
    pub fn cancel_action(env: Env, action_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        storage::admin(&env)?.require_auth();
        storage::queued_action(&env, action_id).ok_or(Error::ActionNotFound)?;
        storage::remove_queued_action(&env, action_id);
        ActionCancelled { action_id }.publish(&env);
        Ok(())
    }

    /// Executes a queued action once its delay has elapsed.
    ///
    /// Callable by anyone. The inner action runs with the same checks as its
    /// direct admin entry point. Emits [`ActionExecuted`].
    ///
    /// # Errors
    /// - [`Error::ActionNotFound`]: no queued action with `action_id` exists.
    /// - [`Error::TimelockNotReady`]: the delay has not elapsed yet.
    /// - [`Error::ActionExpired`]: the grace period has passed.
    pub fn execute_action(env: Env, action_id: u64) -> Result<(), Error> {
        Self::ensure_current_schema(&env)?;
        if storage::is_paused(&env) {
            return Err(Error::Paused);
        }
        let queued = storage::queued_action(&env, action_id).ok_or(Error::ActionNotFound)?;
        let now = env.ledger().timestamp();
        if now < queued.eta {
            return Err(Error::TimelockNotReady);
        }
        if now > queued.eta + TIMELOCK_GRACE_PERIOD {
            return Err(Error::ActionExpired);
        }
        storage::remove_queued_action(&env, action_id);

        match queued.action {
            TimelockedAction::ReassignVerifier(campaign_id, new_verifier) => {
                Self::reassign_verifier_impl(env.clone(), campaign_id, new_verifier)?
            }
            TimelockedAction::SlashVerifier(verifier, campaign_id, slash_amount) => {
                Self::slash_verifier_impl(env.clone(), verifier, campaign_id, slash_amount)?
            }
            TimelockedAction::SetBondRequirement(amount) => {
                Self::set_bond_requirement_impl(&env, amount)?
            }
            TimelockedAction::SetBondWithdrawDelay(delay) => {
                Self::set_bond_withdraw_delay_impl(&env, delay)?;
            }
            TimelockedAction::Upgrade(new_wasm_hash) => {
                Self::upgrade_impl(&env, new_wasm_hash)?;
            }
            TimelockedAction::SetPlatformFee(fee_bps) => {
                Self::set_platform_fee_impl(&env, fee_bps)?;
            }
            TimelockedAction::SetTreasury(treasury) => {
                Self::set_treasury_impl(&env, treasury)?;
            }
            TimelockedAction::SetSlasher(slasher) => {
                Self::set_slasher_impl(&env, slasher)?;
            }
            TimelockedAction::UpdateBeneficiary(campaign_id, new_beneficiary) => {
                Self::update_beneficiary_impl(&env, campaign_id, new_beneficiary)?;
            }
        }

        ActionExecuted { action_id }.publish(&env);
        Ok(())
    }

    /// Returns the queued action `action_id`, or `None` if it was never queued,
    /// cancelled or executed.
    pub fn queued_action(env: Env, action_id: u64) -> Option<QueuedAction> {
        storage::queued_action(&env, action_id)
    }

    // ─── Views ────────────────────────────────────────────────────────────────

    /// Returns `verifier`'s on-chain track record (Issue #119): campaigns
    /// assigned, milestone approvals recorded, campaigns completed and
    /// cancelled while assigned, and the total slashed from their bond. All
    /// zeros for an address that has done nothing. A reassigned campaign counts
    /// for whoever held it at the time of each event.
    pub fn verifier_stats(env: Env, verifier: Address) -> VerifierStats {
        storage::verifier_stats(&env, &verifier)
    }

    /// Returns the number of active (non-completed, non-cancelled) campaigns
    /// currently assigned to `verifier`.
    ///
    /// Reads a single persistent counter entry in constant time with minimal
    /// metering, returning `0` when `verifier` has no active campaigns.
    pub fn get_verifier_campaign_count(env: Env, verifier: Address) -> u32 {
        storage::active_campaigns(&env, &verifier)
    }

    /// Returns the [`Campaign`] for `campaign_id`.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn get_campaign(env: Env, campaign_id: u64) -> Result<Campaign, Error> {
        storage::campaign(&env, campaign_id)
    }

    /// Returns the stored [`CampaignStatus`] for `campaign_id` using the
    /// lightweight status bitmap without deserializing the full [`Campaign`].
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn get_campaign_status(env: Env, campaign_id: u64) -> Result<CampaignStatus, Error> {
        storage::campaign_status(&env, campaign_id)
    }

    /// Returns the remaining amount needed to reach the campaign goal (`goal - raised`).
    ///
    /// Returns `0` if the campaign goal has already been reached or exceeded.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn remaining_to_goal(env: Env, campaign_id: u64) -> Result<i128, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        let remaining = campaign.goal.saturating_sub(campaign.raised);
        Ok(remaining.max(0))
    }

    /// Returns the remaining fundable capacity (`goal - raised`, clamped at `0`)
    /// before `campaign_id` reaches its funding goal.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn get_campaign_headroom(env: Env, campaign_id: u64) -> Result<i128, Error> {
        Self::remaining_to_goal(env, campaign_id)
    }

    /// Returns the next unreleased milestone index and its scheduled amount `(index, amount)`,
    /// or `None` if all milestones have been released.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn next_milestone(env: Env, campaign_id: u64) -> Result<Option<(u32, i128)>, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        let index = campaign.milestones_released;
        if let Some(amount) = campaign.milestones.get(index) {
            Ok(Some((index, amount)))
        } else {
            Ok(None)
        }
    }

    /// Returns the milestone amount schedule and the count of released milestones
    /// `(milestones, milestones_released)` for `campaign_id` without returning
    /// the full [`Campaign`] record.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn get_campaign_milestones(env: Env, campaign_id: u64) -> Result<(Vec<i128>, u32), Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok((campaign.milestones, campaign.milestones_released))
    }

    /// Extends the storage TTL of `campaign_id` so a quiet campaign does not
    /// expire between donations or approvals (Issue #5).
    ///
    /// Anyone may call this, with no authorization, so keeper bots, frontends
    /// or community members can keep long-running climate campaigns alive. It
    /// renews the contract instance entry (admin, token, counters), the
    /// campaign entry and the campaign-wide entries it has: milestone due
    /// dates (kept until past the deadline), split beneficiaries, stream
    /// schedule, donor and pledge lists, start time, slashed recovery and the
    /// cancel-vote total.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn bump_campaign_ttl(env: Env, campaign_id: u64) -> Result<(), Error> {
        storage::bump_campaign_ttl(&env, campaign_id)
    }

    /// Same as [`bump_campaign_ttl`]; kept so existing keepers and bindings
    /// keep working.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn extend_campaign_ttl(env: Env, campaign_id: u64) -> Result<(), Error> {
        storage::bump_campaign_ttl(&env, campaign_id)
    }

    /// Returns the total number of campaigns created (also the next campaign ID).
    pub fn campaign_count(env: Env) -> u64 {
        storage::campaign_count(&env)
    }

    /// Returns the effective status of `campaign_id`.
    ///
    /// If the campaign is stored as [`CampaignStatus::Active`] but the ledger timestamp
    /// has passed its deadline, returns [`CampaignStatus::Expired`]. Otherwise returns
    /// the stored status ([`CampaignStatus::Active`], [`CampaignStatus::Completed`], or
    /// [`CampaignStatus::Cancelled`]).
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn effective_status(env: Env, campaign_id: u64) -> Result<CampaignStatus, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        if Self::is_expired(&env, &campaign) {
            Ok(CampaignStatus::Expired)
        } else {
            Ok(campaign.status)
        }
    }

    /// Returns the number of times `campaign_id`'s verifier has been reassigned.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn verifier_reassignments(env: Env, campaign_id: u64) -> Result<u32, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(campaign.verifier_reassignments)
    }

    /// Returns the milestone due dates for `campaign_id`.
    ///
    /// Returns an empty vector for campaigns created without per-milestone due dates.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn milestone_due_dates(env: Env, campaign_id: u64) -> Result<Vec<u64>, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(
            storage::milestone_due_dates(&env, campaign_id, campaign.deadline)
                .unwrap_or_else(|| Vec::new(&env)),
        )
    }

    /// Returns the due date timestamp for milestone `index` of `campaign_id`,
    /// or `None` if the campaign does not exist, has no per-milestone due dates,
    /// or `index` is out of bounds.
    pub fn get_milestone_due_date(env: Env, campaign_id: u64, index: u32) -> Option<u64> {
        let Ok(campaign) = storage::campaign(&env, campaign_id) else {
            return None;
        };
        storage::milestone_due_dates(&env, campaign_id, campaign.deadline)
            .and_then(|dates| dates.get(index))
    }

    /// Returns `true` if `campaign_id`'s next unapproved milestone has passed
    /// its due date while the campaign is still active.
    ///
    /// Returns `false` when the campaign is on schedule, has no per-milestone
    /// due dates, or is no longer active (`Completed` or `Cancelled`).
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn is_milestone_overdue(env: Env, campaign_id: u64) -> Result<bool, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(Self::is_overdue(&env, &campaign))
    }

    /// Returns the total amount `donor` has contributed to `campaign_id`.
    pub fn contribution_of(env: Env, campaign_id: u64, donor: Address) -> i128 {
        storage::contribution(&env, campaign_id, &donor)
    }

    /// Returns a paginated list of unique donor addresses for `campaign_id`.
    ///
    /// Addresses are returned in stable order (order of first donation). `limit` is clamped
    /// to at most [`MAX_DONORS_PAGE_LIMIT`]. Each donor appears exactly once even after repeat donations.
    pub fn donors(env: Env, campaign_id: u64, start: u32, limit: u32) -> Vec<Address> {
        let all_donors = storage::campaign_donors(&env, campaign_id);
        let total = all_donors.len();
        if start >= total || limit == 0 {
            return Vec::new(&env);
        }

        let effective_limit = limit.min(MAX_DONORS_PAGE_LIMIT);
        let end = (start + effective_limit).min(total);

        let mut page = Vec::new(&env);
        let mut i = start;
        while i < end {
            if let Some(donor) = all_donors.get(i) {
                page.push_back(donor);
            }
            i += 1;
        }
        page
    }

    /// Returns `true` if donors can claim refunds for `campaign_id`.
    ///
    /// Mirrors the availability checks in [`refund`]: a campaign is refundable
    /// if it has been cancelled, if it is active and past its deadline, or if
    /// a milestone is overdue. Returns `false` if the campaign is active and on
    /// schedule, completed, or does not exist.
    pub fn is_refundable(env: Env, campaign_id: u64) -> bool {
        let Ok(campaign) = storage::campaign(&env, campaign_id) else {
            return false;
        };
        Self::is_campaign_refundable(&env, &campaign)
    }

    /// Returns the amount `donor` would receive if they claimed a refund right now.
    ///
    /// Uses the same rounding rules as [`refund`] (rounds down in favor of the contract).
    /// Returns 0 if a refund is not available, if the campaign does not exist, or if
    /// `donor` has no contribution or no unreleased balance remains.
    pub fn refundable_amount(env: Env, campaign_id: u64, donor: Address) -> i128 {
        let Ok(campaign) = storage::campaign(&env, campaign_id) else {
            return 0;
        };
        if !Self::is_campaign_refundable(&env, &campaign) {
            return 0;
        }
        let contributed = storage::contribution(&env, campaign_id, &donor);
        if contributed == 0 || campaign.raised == 0 {
            return 0;
        }
        let pool =
            campaign.raised - campaign.released + storage::slashed_recovery(&env, campaign_id);
        if pool <= 0 {
            return 0;
        }
        let Some(numerator) = contributed.checked_mul(pool) else {
            return 0;
        };
        numerator / campaign.raised
    }

    /// Returns `(true, estimated_amount)` if `donor` can claim a positive refund
    /// for `campaign_id`, or `(false, 0)` otherwise.
    ///
    /// Pairs [`is_refundable`] and [`refundable_amount`] in one read-only call so
    /// clients can verify donor eligibility and display the exact payout matching
    /// [`refund`] without breaking the existing [`is_refundable`] signature.
    pub fn is_refundable_for(env: Env, campaign_id: u64, donor: Address) -> (bool, i128) {
        let amount = Self::refundable_amount(env, campaign_id, donor);
        if amount > 0 {
            (true, amount)
        } else {
            (false, 0)
        }
    }

    /// Returns the slashed verifier bond amount held for `campaign_id`'s donors.
    pub fn slashed_recovery(env: Env, campaign_id: u64) -> i128 {
        storage::slashed_recovery(&env, campaign_id)
    }

    /// Returns the total tokens currently held across all active and
    /// pending-withdrawal verifier bonds.
    pub fn total_bonded(env: Env) -> i128 {
        storage::total_bonded(&env)
    }

    /// Returns the total token obligations held in escrow for `token`,
    /// covering unreleased campaign escrow, slashed recovery reserves,
    /// unclaimed streams, active sponsor pools, and verifier bonds.
    pub fn total_obligations(env: Env, token: Address) -> i128 {
        Self::compute_total_obligations(&env, &token)
    }

    /// Returns `true` if `who` is currently a registered verifier.
    pub fn is_verifier(env: Env, who: Address) -> bool {
        storage::is_verifier(&env, &who)
    }

    /// Returns the off-chain profile URI for `verifier`, or `None` if unset.
    pub fn verifier_profile(env: Env, verifier: Address) -> Option<String> {
        storage::verifier_profile(&env, &verifier)
    }

    /// Returns the current admin address.
    ///
    /// # Errors
    /// - [`Error::NotInitialized`]: the contract has not been initialized.
    pub fn admin(env: Env) -> Result<Address, Error> {
        storage::admin(&env)
    }

    /// Returns the pending admin address nominated via [`propose_admin`], or `None`.
    pub fn pending_admin(env: Env) -> Option<Address> {
        storage::pending_admin(&env)
    }

    /// Returns the token contract address used by all campaigns.
    ///
    /// # Errors
    /// - [`Error::NotInitialized`]: the contract has not been initialized.
    pub fn token(env: Env) -> Result<Address, Error> {
        storage::token(&env)
    }

    /// Returns the semantic version string (`MAJOR.MINOR.PATCH`, e.g. `"0.1.0"`)
    /// of the deployed contract, sourced from `CARGO_PKG_VERSION`.
    ///
    /// This view is read-only and permissionless so deployment scripts,
    /// indexers, and off-chain tools can inspect the running contract version
    /// without checking WASM hashes.
    pub fn version(env: Env) -> String {
        String::from_str(&env, env!("CARGO_PKG_VERSION"))
    }

    /// Returns the [`SponsorPool`] for `sponsor` on `campaign_id`, or `None`.
    pub fn get_sponsor_pool(env: Env, campaign_id: u64, sponsor: Address) -> Option<SponsorPool> {
        storage::sponsor_pool(&env, campaign_id, &sponsor)
    }

    /// Returns all active [`SponsorPool`] records for `campaign_id`.
    ///
    /// Iterates the campaign's registered sponsors on-chain without requiring an
    /// external indexer, and excludes pools whose unused balance has already
    /// been returned ([`SponsorPoolStatus::Returned`]).
    pub fn get_sponsor_pools_for_campaign(env: Env, campaign_id: u64) -> Vec<SponsorPool> {
        let sponsors = storage::campaign_sponsors(&env, campaign_id);
        let mut pools = Vec::new(&env);
        for sponsor in sponsors.iter() {
            if let Some(pool) = storage::sponsor_pool(&env, campaign_id, &sponsor)
                && pool.status == SponsorPoolStatus::Active
            {
                pools.push_back(pool);
            }
        }
        pools
    }

    /// Returns the [`Pledge`] with the given `pledge_id`, or `None`.
    pub fn get_pledge(env: Env, pledge_id: u64) -> Option<Pledge> {
        storage::pledge(&env, pledge_id)
    }

    /// Returns all active, non-exhausted [`Pledge`] records for `campaign_id`.
    ///
    /// Cancelled pledges (`active == false`) and fully pulled pledges
    /// (`pulled_amount >= pledged_amount`) are excluded. Returns an empty
    /// vector if no active pledges exist for `campaign_id`.
    pub fn get_active_pledges_for_campaign(env: Env, campaign_id: u64) -> Vec<Pledge> {
        let pledge_ids = storage::campaign_pledges(&env, campaign_id);
        let mut active = Vec::new(&env);
        for pledge_id in pledge_ids.iter() {
            if let Some(p) = storage::pledge(&env, pledge_id)
                && p.active
                && p.pulled_amount < p.pledged_amount
            {
                active.push_back(p);
            }
        }
        active
    }

    /// Returns the list of verifiers who have approved milestone `milestone_index`.
    pub fn get_milestone_approvals(
        env: Env,
        campaign_id: u64,
        milestone_index: u32,
    ) -> Vec<Address> {
        storage::milestone_approvals(&env, campaign_id, milestone_index)
    }

    /// Returns the list of proof URIs submitted by verifiers who approved milestone `milestone_index`.
    pub fn get_milestone_approval_proofs(
        env: Env,
        campaign_id: u64,
        milestone_index: u32,
    ) -> Vec<String> {
        storage::milestone_approval_proofs(&env, campaign_id, milestone_index)
    }

    /// Returns the configured approval cooldown in seconds for `campaign_id`.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn approval_cooldown(env: Env, campaign_id: u64) -> Result<u64, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(campaign.approval_cooldown)
    }

    /// Returns the ledger timestamp when the last milestone was approved/released,
    /// or `0` if no milestone has been approved yet.
    ///
    /// # Errors
    /// - [`Error::CampaignNotFound`]: no campaign with `campaign_id` exists.
    pub fn last_approval_time(env: Env, campaign_id: u64) -> Result<u64, Error> {
        let campaign = storage::campaign(&env, campaign_id)?;
        Ok(campaign.last_approval_time)
    }

    /// Returns the current platform fee in basis points (default: 0).
    pub fn platform_fee(env: Env) -> u32 {
        storage::platform_fee(&env)
    }

    /// Returns the current platform treasury address, or `None` if not configured.
    pub fn treasury(env: Env) -> Option<Address> {
        storage::treasury(&env)
    }

    /// Returns `true` if the contract is currently paused.
    pub fn is_paused(env: Env) -> bool {
        storage::is_paused(&env)
    }

    // ─── Internal ─────────────────────────────────────────────────────────────

    // load_admin/load_slasher removed (#344): entry points now propagate
    // storage::admin(...)? / storage::slasher(...)? as typed Result errors.

    // Removed alongside load_admin (#344).

    fn require_role(env: &Env, caller: &Address, role: Role) -> Result<(), Error> {
        if storage::admin(env).is_ok_and(|a| *caller == a)
            || storage::has_role(env, Role::Admin, caller)
            || storage::has_role(env, role, caller)
        {
            Ok(())
        } else {
            Err(Error::Unauthorized)
        }
    }

    /// Validates that `milestone_due_dates` are strictly in the future,
    /// monotonically increasing, and do not exceed `deadline`.
    fn validate_milestone_due_dates(
        env: &Env,
        deadline: u64,
        milestone_due_dates: &Vec<u64>,
    ) -> Result<(), Error> {
        let now = env.ledger().timestamp();
        let mut prev_due = 0u64;
        for (i, due_date) in milestone_due_dates.iter().enumerate() {
            if due_date <= now {
                return Err(Error::DeadlineInPast);
            }
            if i > 0 && due_date <= prev_due {
                return Err(Error::InvalidMilestones);
            }
            if due_date > deadline {
                return Err(Error::InvalidMilestones);
            }
            prev_due = due_date;
        }
        Ok(())
    }

    /// Validates that `milestones` contains between 1 and [`MAX_MILESTONES`]
    /// strictly positive amounts and returns their checked sum.
    fn validate_milestones(milestones: &Vec<i128>) -> Result<i128, Error> {
        if milestones.is_empty() || milestones.len() > MAX_MILESTONES {
            return Err(Error::InvalidMilestones);
        }
        let mut goal: i128 = 0;
        for amount in milestones.iter() {
            if amount <= 0 {
                return Err(Error::InvalidMilestones);
            }
            goal = goal.checked_add(amount).ok_or(Error::InvalidMilestones)?;
        }
        Ok(goal)
    }

    /// Transitions an active campaign to `Cancelled`, settles running streams,
    /// releases verifier active-campaign locks, and updates verifier cancellation stats.
    fn cancel_campaign_state(env: &Env, campaign: &mut Campaign, cancelled_by: Option<&Address>) {
        campaign.status = CampaignStatus::Cancelled;
        storage::set_campaign_status(env, campaign.id, campaign.status);
        storage::remove_pending_approval(env, campaign.id);
        if campaign.raised == 0 {
            storage::cleanup_unfunded_campaign(env, campaign.id);
        } else {
            storage::remove_milestone_due_dates(env, campaign.id);
            Self::settle_streams(env, campaign);
        }
        storage::save_campaign(env, campaign);
        Self::close_verifier_assignments(env, &campaign.verifiers);
        Self::bump_all_verifiers(env, &campaign.verifiers, |s| s.campaigns_cancelled += 1);
        if let Some(caller) = cancelled_by {
            let unreleased_amount = campaign.raised.saturating_sub(campaign.released);
            CampaignCancelled {
                campaign_id: campaign.id,
                caller: caller.clone(),
                unreleased_amount,
            }
            .publish(env);
        }
    }

    fn ensure_open(env: &Env, campaign: &Campaign) -> Result<(), Error> {
        if campaign.status != CampaignStatus::Active {
            return Err(Error::CampaignNotActive);
        }
        if Self::is_expired(env, campaign) {
            return Err(Error::CampaignExpired);
        }
        if Self::is_overdue(env, campaign) {
            return Err(Error::MilestoneOverdue);
        }
        Ok(())
    }

    /// Applies `update` to one verifier's track record (Issue #119).
    fn bump_verifier(env: &Env, who: &Address, update: impl FnOnce(&mut VerifierStats)) {
        let mut stats = storage::verifier_stats(env, who);
        update(&mut stats);
        storage::save_verifier_stats(env, who, &stats);
    }

    /// Applies `update` to the track record of every verifier on a campaign.
    fn bump_all_verifiers(env: &Env, who: &Vec<Address>, update: impl Fn(&mut VerifierStats)) {
        for verifier in who.iter() {
            Self::bump_verifier(env, &verifier, &update);
        }
    }

    /// Fails while stored data is older than this build expects (Issue #118).
    fn ensure_current_schema(env: &Env) -> Result<(), Error> {
        if storage::schema_version(env) < SCHEMA_VERSION {
            return Err(Error::MigrationPending);
        }
        Ok(())
    }

    /// Executes a cross-contract `token::Client::transfer` using `try_transfer`
    /// so Stellar Asset Contract failures (insufficient balance, missing
    /// authorization, frozen trustline, or contract limits) propagate as
    /// [`Error::TokenTransferFailed`] rather than an unhandled host panic.
    ///
    /// When this returns an error, any storage mutations made earlier in the
    /// same contract invocation are rolled back atomically by the Soroban host.
    fn safe_transfer(
        env: &Env,
        token: &Address,
        from: &Address,
        to: &Address,
        amount: i128,
    ) -> Result<(), Error> {
        let client = token::Client::new(env, token);
        match client.try_transfer(from, to, &amount) {
            Ok(Ok(())) => Ok(()),
            _ => Err(Error::TokenTransferFailed),
        }
    }

    /// Transfers `amount` tokens from `from` to `to` only when `amount > 0`,
    /// avoiding zero-value cross-contract token calls and propagating any asset
    /// contract failure as [`Error::TokenTransferFailed`].
    fn transfer_if_positive(
        env: &Env,
        token_addr: &Address,
        from: &Address,
        to: &Address,
        amount: i128,
    ) -> Result<(), Error> {
        if amount > 0 {
            Self::safe_transfer(env, token_addr, from, to, amount)?;
        }
        Ok(())
    }

    /// Pays `amount` out of escrow to the campaign's beneficiary, or splits it
    /// across its beneficiaries (Issue #116). Every share is rounded down and
    /// the leftover goes to the first beneficiary, so the payments always sum to
    /// exactly `amount`.
    fn pay_beneficiaries(env: &Env, campaign: &Campaign, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Ok(());
        }
        let from = env.current_contract_address();
        let Some(list) = storage::beneficiaries(env, campaign.id) else {
            return Self::transfer_if_positive(
                env,
                &campaign.token,
                &from,
                &campaign.beneficiary,
                amount,
            );
        };

        let mut shares: Vec<i128> = Vec::new(env);
        let mut paid: i128 = 0;
        for b in list.iter() {
            let share = amount * (b.bps as i128) / MAX_RATIO_BPS as i128;
            paid += share;
            shares.push_back(share);
        }
        let dust = amount - paid;
        for (i, b) in list.iter().enumerate() {
            let mut share = shares.get(i as u32).unwrap();
            if i == 0 {
                share += dust;
            }
            if share > 0 {
                Self::safe_transfer(env, &campaign.token, &from, &b.to, share)?;
                BeneficiaryPaid {
                    campaign_id: campaign.id,
                    recipient: b.to,
                    amount: share,
                }
                .publish(env);
            }
        }
        Ok(())
    }

    /// Splits a streamed claim across split-payout beneficiaries using cumulative
    /// targets (`total_claimed * bps / 10_000 - already_paid`) so repeated
    /// micro-claims cannot skew rounding dust to the first beneficiary.
    fn pay_streamed_beneficiaries(
        env: &Env,
        campaign: &Campaign,
        claimable: i128,
        total_claimed: i128,
    ) -> Result<(), Error> {
        if claimable <= 0 {
            return Ok(());
        }
        let from = env.current_contract_address();
        let Some(list) = storage::beneficiaries(env, campaign.id) else {
            return Self::transfer_if_positive(
                env,
                &campaign.token,
                &from,
                &campaign.beneficiary,
                claimable,
            );
        };

        let mut payouts: Vec<i128> = Vec::new(env);
        let mut already_paid_list: Vec<i128> = Vec::new(env);
        let mut remaining = claimable;
        for b in list.iter() {
            let already_paid = storage::stream_beneficiary_paid(env, campaign.id, &b.to);
            let target = total_claimed * (b.bps as i128) / MAX_RATIO_BPS as i128;
            let owed = (target - already_paid).max(0);
            let pay = owed.min(remaining);
            remaining -= pay;
            payouts.push_back(pay);
            already_paid_list.push_back(already_paid);
        }
        for (i, b) in list.iter().enumerate() {
            let idx = i as u32;
            let mut pay = payouts.get(idx).unwrap();
            if i == 0 && remaining > 0 {
                pay += remaining;
            }
            if pay > 0 {
                let new_paid = already_paid_list.get(idx).unwrap() + pay;
                storage::set_stream_beneficiary_paid(env, campaign.id, &b.to, new_paid);
                Self::safe_transfer(env, &campaign.token, &from, &b.to, pay)?;
                BeneficiaryPaid {
                    campaign_id: campaign.id,
                    recipient: b.to,
                    amount: pay,
                }
                .publish(env);
            }
        }
        Ok(())
    }

    /// Cancels `campaign` if its cancel votes have reached the threshold after
    /// the stall period (Issue #114).
    fn cancel_by_vote(
        env: &Env,
        campaign: &mut Campaign,
        cancelled_by: Option<&Address>,
    ) -> Result<(), Error> {
        let base = campaign
            .last_approval_time
            .max(storage::campaign_start(env, campaign.id));
        if base == 0 || env.ledger().timestamp() < base.saturating_add(STALL_PERIOD) {
            return Err(Error::NotStalled);
        }
        let votes = storage::cancel_vote_total(env, campaign.id);
        if votes <= 0 {
            return Err(Error::VoteThresholdNotReached);
        }
        let lhs = votes.checked_mul(BPS_DENOM).ok_or(Error::InvalidAmount)?;
        let rhs = campaign
            .raised
            .checked_mul(CANCEL_VOTE_BPS)
            .ok_or(Error::InvalidAmount)?;
        if lhs < rhs {
            return Err(Error::VoteThresholdNotReached);
        }

        let caller = cancelled_by
            .cloned()
            .unwrap_or_else(|| env.current_contract_address());
        Self::cancel_campaign_state(env, campaign, Some(&caller));
        Ok(())
    }

    /// Keeps a donor's active cancel vote and the campaign's total cancel-vote
    /// weight synchronized when the donor adds more funds to the campaign.
    fn sync_active_cancel_vote(env: &Env, campaign_id: u64, donor: &Address, delta: i128) {
        if delta <= 0 {
            return;
        }
        let current_vote = storage::cancel_vote(env, campaign_id, donor);
        if current_vote > 0 {
            storage::set_cancel_vote(env, campaign_id, donor, current_vote + delta);
            let total = storage::cancel_vote_total(env, campaign_id) + delta;
            storage::set_cancel_vote_total(env, campaign_id, total);
        }
    }

    /// Returns a caller's direct donor contribution eligible for governance
    /// voting (`vote_cancel` and `block_milestone`), excluding any sponsor
    /// matching pool funds credited for pro-rata refund accounting.
    fn donor_voting_weight(env: &Env, campaign_id: u64, caller: &Address) -> i128 {
        let total_contribution = storage::contribution(env, campaign_id, caller);
        let sponsor_matched = storage::sponsor_pool(env, campaign_id, caller)
            .map(|pool| pool.matched)
            .unwrap_or(0);
        total_contribution.saturating_sub(sponsor_matched)
    }

    /// How much of `stream` has vested at the current ledger time.
    fn vested(env: &Env, stream: &Stream) -> i128 {
        if stream.duration == 0 {
            return stream.total;
        }
        let elapsed = env.ledger().timestamp().saturating_sub(stream.start);
        if elapsed >= stream.duration {
            return stream.total;
        }
        stream
            .total
            .checked_mul(elapsed as i128)
            .map(|scaled| scaled / stream.duration as i128)
            .unwrap_or(stream.total)
    }

    /// Ends every running stream at its vested amount (Issue #117): the vested
    /// part stays claimable by the beneficiary and the unvested part leaves
    /// `released`, so it returns to the donors' refund pool. Returns whether
    /// anything changed. Settled streams have `duration == 0` and are skipped.
    fn settle_streams(env: &Env, campaign: &mut Campaign) -> bool {
        let mut changed = false;
        for index in 0..campaign.milestones_released {
            if let Some(mut stream) = storage::stream(env, campaign.id, index)
                && stream.duration > 0
            {
                let vested = Self::vested(env, &stream);
                campaign.released -= stream.total - vested;
                stream.total = vested;
                stream.duration = 0;
                storage::save_stream(env, campaign.id, index, &stream);
                changed = true;
            }
        }
        changed
    }

    /// Counts a new campaign against each of its verifiers (Issue #129).
    fn open_verifier_assignments(env: &Env, verifiers: &Vec<Address>) {
        for verifier in verifiers.iter() {
            let count = storage::active_campaigns(env, &verifier);
            storage::set_active_campaigns(env, &verifier, count + 1);
        }
    }

    /// Releases a campaign from each of its verifiers once it is completed or
    /// cancelled, or moved to another verifier (Issue #129).
    fn close_verifier_assignments(env: &Env, verifiers: &Vec<Address>) {
        for verifier in verifiers.iter() {
            let count = storage::active_campaigns(env, &verifier);
            storage::set_active_campaigns(env, &verifier, count.saturating_sub(1));
        }
    }

    /// Pull pledge funds proportionally toward the unfunded portion of
    /// `milestone_requirement`.
    ///
    /// Returns the total amount actually pulled from pledges.
    ///
    /// Algorithm:
    /// 1. Compute available escrow (`campaign.raised - campaign.released`) and
    ///    unfunded requirement (`needed = milestone_requirement.saturating_sub(available)`).
    ///    If `needed == 0`, return `0` without pulling from pledges.
    /// 2. Collect all active pledges for the campaign and total remaining pledge capacity.
    /// 3. For each pledge compute its proportional share of `needed`.
    /// 4. Clamp to: min(share, pledge.remaining, allowance, balance, headroom).
    /// 5. If pull > 0, transfer and record contribution.
    /// 6. If allowance == 0 or pull == 0, emit PledgeSkipped.
    ///
    /// Rounding: each share is `needed * pledge.remaining / total_remaining`,
    /// using integer division truncated toward zero. Any unallocated remainder
    /// stays in the milestone's existing funded balance.
    fn pull_pledges(
        env: &Env,
        campaign_id: u64,
        milestone_requirement: i128,
        campaign: &mut Campaign,
    ) -> i128 {
        let available = campaign.raised - campaign.released;
        let needed = milestone_requirement.saturating_sub(available);
        if needed <= 0 {
            return 0;
        }

        let tok = token::Client::new(env, &campaign.token);
        let contract_addr = env.current_contract_address();

        // Phase 1: gather active pledge IDs for this campaign.
        let mut total_remaining: i128 = 0;
        // Only this campaign's own pledge ids are read (#125). Pledges that are
        // cancelled or fully pulled are dropped from the list so it stays short.
        let pledge_ids = storage::campaign_pledges(env, campaign_id);
        let mut active_pledge_ids: Vec<u64> = Vec::new(env);
        for pledge_id in pledge_ids.iter() {
            if let Some(p) = storage::pledge(env, pledge_id)
                && p.active
                && p.pulled_amount < p.pledged_amount
            {
                total_remaining += p.pledged_amount - p.pulled_amount;
                active_pledge_ids.push_back(pledge_id);
            }
        }
        if active_pledge_ids.len() != pledge_ids.len() {
            storage::save_campaign_pledges(env, campaign_id, &active_pledge_ids);
        }
        if total_remaining == 0 || active_pledge_ids.is_empty() {
            return 0;
        }

        // Phase 2: pull proportionally toward `needed`, loading each pledge on demand.
        let mut total_pulled: i128 = 0;

        for pledge_id in active_pledge_ids.iter() {
            // Pulled pledges count towards `raised`, which must never pass the goal.
            let headroom = campaign.goal.saturating_sub(campaign.raised);
            if headroom <= 0 {
                break;
            }

            let Some(mut pledge) = storage::pledge(env, pledge_id) else {
                continue;
            };

            let pledge_remaining = pledge.pledged_amount - pledge.pulled_amount;

            // Proportional share: needed * pledge_remaining / total_remaining.
            let numerator = match needed.checked_mul(pledge_remaining) {
                Some(n) => n,
                None => {
                    PledgeSkipped {
                        pledge_id: pledge.pledge_id,
                        campaign_id,
                        donor: pledge.donor.clone(),
                        reason: SKIP_REASON_OVERFLOW,
                    }
                    .publish(env);
                    continue;
                }
            };
            let share = numerator / total_remaining;

            if share <= 0 {
                PledgeSkipped {
                    pledge_id: pledge.pledge_id,
                    campaign_id,
                    donor: pledge.donor.clone(),
                    reason: SKIP_REASON_EXHAUSTED,
                }
                .publish(env);
                continue;
            }

            // Check allowance.
            let allowance = tok.allowance(&pledge.donor, &contract_addr);
            if allowance <= 0 {
                PledgeSkipped {
                    pledge_id: pledge.pledge_id,
                    campaign_id,
                    donor: pledge.donor.clone(),
                    reason: SKIP_REASON_NO_ALLOWANCE,
                }
                .publish(env);
                continue;
            }

            // The allowance only authorises spending; the wallet may be empty.
            let balance = tok.balance(&pledge.donor);
            if balance <= 0 {
                PledgeSkipped {
                    pledge_id: pledge.pledge_id,
                    campaign_id,
                    donor: pledge.donor.clone(),
                    reason: SKIP_REASON_INSUFFICIENT_BALANCE,
                }
                .publish(env);
                continue;
            }

            // Clamp to what is actually available.
            let pull = share
                .min(pledge_remaining)
                .min(allowance)
                .min(balance)
                .min(headroom);
            if pull <= 0 {
                PledgeSkipped {
                    pledge_id: pledge.pledge_id,
                    campaign_id,
                    donor: pledge.donor.clone(),
                    reason: SKIP_REASON_NO_ALLOWANCE,
                }
                .publish(env);
                continue;
            }

            // Transfer tokens from donor to contract using non-panicking `try_transfer_from`
            // so asset contract failures skip the pledge cleanly without corrupting state.
            if !matches!(
                tok.try_transfer_from(&contract_addr, &pledge.donor, &contract_addr, &pull),
                Ok(Ok(()))
            ) {
                PledgeSkipped {
                    pledge_id: pledge.pledge_id,
                    campaign_id,
                    donor: pledge.donor.clone(),
                    reason: SKIP_REASON_TRANSFER_FAILED,
                }
                .publish(env);
                continue;
            }

            // Update pledge record.
            pledge.pulled_amount += pull;
            if pledge.pulled_amount >= pledge.pledged_amount {
                pledge.active = false;
            }
            storage::save_pledge(env, &pledge);

            // Record as contribution so donor shares in refunds.
            storage::add_contribution(env, campaign_id, &pledge.donor, pull);
            storage::add_campaign_donor(env, campaign_id, &pledge.donor);

            // Increase campaign.raised.
            campaign.raised = campaign.raised.checked_add(pull).unwrap_or(campaign.raised);
            total_pulled += pull;

            PledgePulled {
                pledge_id: pledge.pledge_id,
                campaign_id,
                donor: pledge.donor.clone(),
                pulled_amount: pull,
            }
            .publish(env);
        }

        total_pulled
    }

    fn is_overdue(env: &Env, campaign: &Campaign) -> bool {
        if campaign.status != CampaignStatus::Active {
            return false;
        }
        if let Some(due_dates) = storage::milestone_due_dates(env, campaign.id, campaign.deadline)
            && let Some(due_date) = due_dates.get(campaign.milestones_released)
            && env.ledger().timestamp() > due_date
        {
            return true;
        }
        false
    }

    fn is_expired(env: &Env, campaign: &Campaign) -> bool {
        campaign.status == CampaignStatus::Active && env.ledger().timestamp() > campaign.deadline
    }

    fn is_campaign_refundable(env: &Env, campaign: &Campaign) -> bool {
        let ended = campaign.status == CampaignStatus::Cancelled || Self::is_expired(env, campaign);
        ended || Self::is_overdue(env, campaign)
    }

    /// Computes total token obligations for `token` in O(1): the incremental
    /// per-token obligation counter maintained by [`Self::sync_token_obligation`]
    /// plus active/pending-withdrawal verifier bonds when `token` is the
    /// default bond token.
    fn compute_total_obligations(env: &Env, token: &Address) -> i128 {
        let mut total = storage::token_obligation(env, token);

        if storage::token(env).is_ok_and(|t| *token == t) {
            total += storage::total_bonded(env);
        }

        total
    }

    /// Records the change of `campaign`'s obligation since `before` into the
    /// per-token obligation counter. Call after persisting the change, with
    /// `before` captured while storage still held the pre-change state.
    fn sync_token_obligation(env: &Env, campaign: &Campaign, before: i128) {
        let after = Self::campaign_obligation(env, campaign);
        if after != before {
            storage::add_token_obligation(env, &campaign.token, after - before);
        }
    }

    /// Computes the remaining token obligation held in escrow for `campaign`.
    /// Also used to maintain the incremental per-token obligation counter.
    fn campaign_obligation(env: &Env, campaign: &Campaign) -> i128 {
        let id = campaign.id;
        let mut total: i128 = 0;

        for index in 0..campaign.milestones_released {
            if let Some(stream) = storage::stream(env, id, index) {
                total += (stream.total - stream.claimed).max(0);
            }
        }

        for sponsor in storage::campaign_sponsors(env, id).iter() {
            if let Some(pool) = storage::sponsor_pool(env, id, &sponsor) {
                total += pool.remaining.max(0);
            }
        }

        if campaign.status != CampaignStatus::Completed {
            let refunded = storage::total_refunded(env, id);
            let escrow_pool = (campaign.raised - campaign.released
                + storage::slashed_recovery(env, id)
                - refunded)
                .max(0);

            if escrow_pool > 0 {
                let ended = campaign.status == CampaignStatus::Cancelled
                    || Self::is_expired(env, campaign)
                    || Self::is_overdue(env, campaign);
                let all_refunded = ended
                    && storage::campaign_donors(env, id)
                        .iter()
                        .all(|donor| storage::contribution(env, id, &donor) == 0);
                if !all_refunded {
                    total += escrow_pool;
                }
            }
        }

        total
    }
}
