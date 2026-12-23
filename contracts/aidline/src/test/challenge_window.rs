// ─── Issue #115: challenge window before a milestone is paid ─────────────────

use super::*;
use crate::MAX_CHALLENGE_WINDOW;

const WINDOW: u64 = 2 * DAY;

fn windowed(s: &Setup, window: u64) -> u64 {
    s.client.create_campaign_challenge_window(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://challenge"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 300, 300, 400],
        &window,
    )
}

fn jump(s: &Setup, seconds: u64) {
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + seconds);
}

fn funded(s: &Setup, window: u64) -> u64 {
    let id = windowed(s, window);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);
    id
}

#[test]
fn funds_move_only_when_the_proposal_is_finalized_after_the_window() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);

    assert_eq!(
        s.client
            .propose_milestone_approval(&id, &s.verifier, &s.proof()),
        0
    );
    assert!(
        !s.env.events().all().events().is_empty(),
        "MilestoneProposed"
    );
    assert_eq!(s.token.balance(&s.beneficiary), 0);
    assert_eq!(s.client.get_campaign(&id).milestones_released, 0);
    assert!(s.client.pending_approval(&id).is_some());

    assert_eq!(
        s.client.try_finalize_milestone(&id),
        Err(Ok(Error::WindowNotElapsed))
    );

    jump(&s, WINDOW);
    assert_eq!(s.client.finalize_milestone(&id), 300);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.get_campaign(&id).milestones_released, 1);
    assert!(s.client.pending_approval(&id).is_none());
    assert_eq!(
        s.client.try_finalize_milestone(&id),
        Err(Ok(Error::NoProposal))
    );
}

#[test]
fn finalization_fails_if_campaign_verifier_was_removed() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);
    s.client.approve_milestone(&id, &s.proof());
    s.client.remove_verifier(&s.admin, &s.verifier);
    jump(&s, WINDOW);
    assert_eq!(s.client.try_finalize_milestone(&id), Err(Ok(Error::NotVerifier)));
}

#[test]
fn block_quorum_uses_raised_total_at_proposal_time() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);
    s.client.approve_milestone(&id, &s.proof());
    let blocker = s.donor(300);
    s.client.donate(&blocker, &id, &300);
    let later = s.donor(1_000);
    s.client.donate(&later, &id, &1_000);
    assert!(s.client.block_milestone(&blocker, &id));
}

#[test]
fn approve_milestone_cannot_bypass_the_window_or_stack_proposals() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);

    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.token.balance(&s.beneficiary), 0);
    assert!(s.client.pending_approval(&id).is_some());

    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::ProposalPending))
    );
}

#[test]
fn a_window_of_zero_pays_immediately_like_before() {
    let s = Setup::new();
    let id = funded(&s, 0);

    assert_eq!(s.client.challenge_window(&id), 0);
    assert_eq!(
        s.client
            .try_propose_milestone_approval(&id, &s.verifier, &s.proof()),
        Err(Ok(Error::NoChallengeWindow))
    );
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert!(s.client.pending_approval(&id).is_none());
}

#[test]
fn the_admin_can_block_and_the_approval_can_be_proposed_again() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);
    s.client.approve_milestone(&id, &s.proof());

    assert!(s.client.block_milestone(&s.admin, &id));
    assert!(
        !s.env.events().all().events().is_empty(),
        "MilestoneBlocked"
    );
    assert!(s.client.pending_approval(&id).is_none());
    assert_eq!(s.token.balance(&s.beneficiary), 0);
    assert_eq!(
        s.client.try_finalize_milestone(&id),
        Err(Ok(Error::NoProposal))
    );

    // Back to pending: the verifier proposes it again and it can finalize.
    s.client.approve_milestone(&id, &s.proof());
    jump(&s, WINDOW);
    s.client.finalize_milestone(&id);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
}

#[test]
fn donors_block_by_weighted_quorum_once_each() {
    let s = Setup::new();
    let id = windowed(&s, WINDOW);
    let (a, b, c) = (s.donor(200), s.donor(150), s.donor(650));
    s.client.donate(&a, &id, &200);
    s.client.donate(&b, &id, &150);
    s.client.donate(&c, &id, &650);
    s.client.approve_milestone(&id, &s.proof());

    // The quorum is 30% of 1000 raised: 200 is not enough, and counts once.
    assert!(!s.client.block_milestone(&a, &id));
    assert_eq!(
        s.client.try_block_milestone(&a, &id),
        Err(Ok(Error::AlreadyChallenged))
    );
    assert!(s.client.pending_approval(&id).is_some());

    let outsider = s.donor(10);
    assert_eq!(
        s.client.try_block_milestone(&outsider, &id),
        Err(Ok(Error::NothingToRefund))
    );

    // 200 + 150 = 350 reaches it.
    assert!(s.client.block_milestone(&b, &id));
    assert!(s.client.pending_approval(&id).is_none());
}

#[test]
fn blocking_after_the_window_is_too_late() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);
    s.client.approve_milestone(&id, &s.proof());

    jump(&s, WINDOW);
    assert_eq!(
        s.client.try_block_milestone(&s.admin, &id),
        Err(Ok(Error::WindowClosed))
    );
    s.client.finalize_milestone(&id);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
}

#[test]
fn the_window_has_a_maximum() {
    let s = Setup::new();
    assert!(
        s.client
            .try_create_campaign_challenge_window(
                &s.creator,
                &s.beneficiary,
                &s.verifier,
                &s.token.address,
                &CampaignKind::Emergency,
                &String::from_str(&s.env, "ipfs://max"),
                &(s.env.ledger().timestamp() + 30 * DAY),
                &vec![&s.env, 300, 300, 400],
                &MAX_CHALLENGE_WINDOW,
            )
            .is_ok()
    );
    assert_eq!(
        s.client.try_create_campaign_challenge_window(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &String::from_str(&s.env, "ipfs://toolong"),
            &(s.env.ledger().timestamp() + 30 * DAY),
            &vec![&s.env, 300, 300, 400],
            &(MAX_CHALLENGE_WINDOW + 1),
        ),
        Err(Ok(Error::InvalidChallengeWindow))
    );
}

// ─── Issue #299: a blocked proposal leaves no stale proof URIs ───────────────

#[test]
fn blocking_clears_the_proof_uris_so_a_reproposal_starts_clean() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);
    let bad = String::from_str(&s.env, "ipfs://bad-proof");

    s.client.propose_milestone_approval(&id, &s.verifier, &bad);
    assert_eq!(s.client.get_milestone_approval_proofs(&id, &0).len(), 1);

    assert!(s.client.block_milestone(&s.admin, &id));
    assert!(s.client.get_milestone_approval_proofs(&id, &0).is_empty());

    // The re-proposal records only the new proof URI.
    let good = String::from_str(&s.env, "ipfs://good-proof");
    s.client.propose_milestone_approval(&id, &s.verifier, &good);
    let proofs = s.client.get_milestone_approval_proofs(&id, &0);
    assert_eq!(proofs.len(), 1);
    assert_eq!(proofs.get(0).unwrap(), good);
}

#[test]
fn cancelling_campaign_clears_pending_approval() {
    let s = Setup::new();
    let id = funded(&s, WINDOW);

    s.client
        .propose_milestone_approval(&id, &s.verifier, &s.proof());
    assert!(s.client.pending_approval(&id).is_some());

    s.client.cancel_campaign(&s.creator, &id);
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);
    assert!(s.client.pending_approval(&id).is_none());
}

#[test]
fn vote_cancel_clears_pending_approval() {
    let s = Setup::new();
    let id = windowed(&s, WINDOW);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    s.client
        .propose_milestone_approval(&id, &s.verifier, &s.proof());
    assert!(s.client.pending_approval(&id).is_some());

    jump(&s, crate::STALL_PERIOD);
    assert!(s.client.vote_cancel(&donor, &id));
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);
    assert!(s.client.pending_approval(&id).is_none());
}

#[test]
fn block_milestone_returns_invalid_amount_on_quorum_overflow() {
    let s = Setup::new();
    let huge = i128::MAX / 10_000 + 1;
    let id = s.client.create_campaign_challenge_window(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://overflow-block"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, huge],
        &WINDOW,
    );
    let donor = s.donor(huge);
    s.client.donate(&donor, &id, &huge);
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(
        s.client.try_block_milestone(&donor, &id),
        Err(Ok(Error::InvalidAmount))
    );
}

// ── Verifier reassignment vs pending approvals (#346, #347) ─────────────────
#[test]
fn reassign_verifier_is_blocked_while_a_proposal_is_pending() {
    let s = Setup::new();
    let id = funded(&s, 0);
    s.client.approve_milestone(&id, &s.proof());
    assert!(s.client.pending_approval(&id).is_some());
    let replacement = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &replacement);
    assert_eq!(
        s.client.try_reassign_verifier(&id, &replacement),
        Err(Ok(Error::ProposalPending))
    );
    // Block the proposal, then reassignment succeeds.
    assert!(s.client.block_milestone(&s.admin, &id));
    s.client.reassign_verifier(&id, &replacement);
    let c = s.client.get_campaign(&id);
    assert_eq!(c.verifier, replacement);
}

#[test]
fn reassign_verifier_clears_partial_approvals_and_proofs_for_current_milestone() {
    let s = Setup::new();
    let id = funded(&s, 0);
    s.client.approve_milestone(&id, &s.proof());
    assert!(s.client.block_milestone(&s.admin, &id));
    let replacement = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &replacement);
    s.client.reassign_verifier(&id, &replacement);
    let approvals_cleared = s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .get::<crate::types::DataKey, soroban_sdk::Vec<soroban_sdk::Address>>(
                &crate::types::DataKey::MilestoneApprovals(id, 0),
            )
            .is_none()
    });
    assert!(approvals_cleared);
    let proofs_cleared = s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .get::<crate::types::DataKey, soroban_sdk::Vec<soroban_sdk::String>>(
                &crate::types::DataKey::MilestoneApprovalProofs(id, 0),
            )
            .is_none()
    });
    assert!(proofs_cleared);
    assert!(s.client.pending_approval(&id).is_none());
}

#[test]
fn emergency_fast_track_is_rejected_when_challenge_window_is_configured() {
    let s = Setup::new();
    let id = funded(&s, 7 * DAY);

    assert_eq!(
        s.client.try_emergency_fast_track(&id),
        Err(Ok(Error::NotEmergencyCampaign))
    );
    assert_eq!(s.token.balance(&s.beneficiary), 0);

    // Standard Emergency campaigns with challenge_window == 0 still allow fast track.
    let no_window_id = funded(&s, 0);
    assert_eq!(s.client.emergency_fast_track(&no_window_id), 200);
    assert_eq!(s.token.balance(&s.beneficiary), 200);
}
