use super::*;

#[test]
fn creates_campaign_with_goal_from_milestones() {
    let s = Setup::new();
    let id = s.campaign();

    let c = s.client.get_campaign(&id);
    assert_eq!(id, 0);
    assert_eq!(c.goal, 1000);
    assert_eq!(c.status, CampaignStatus::Active);
    assert_eq!(c.kind, CampaignKind::Emergency);
    assert_eq!(s.client.campaign_count(), 1);
}

#[test]
fn rejects_unknown_verifier() {
    let s = Setup::new();
    let stranger = Address::generate(&s.env);
    let res = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &stranger,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://trees"),
        &(s.env.ledger().timestamp() + DAY),
        &vec![&s.env, 100],
    );
    assert_eq!(res, Err(Ok(Error::NotVerifier)));
}

#[test]
fn rejects_conflict_of_interest() {
    let s = Setup::new();
    let future = s.env.ledger().timestamp() + DAY;
    let uri = String::from_str(&s.env, "ipfs://trees");

    // Verifier is also creator
    let res_creator = s.client.try_create_campaign(
        &s.verifier,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &future,
        &vec![&s.env, 100],
    );
    assert_eq!(res_creator, Err(Ok(Error::ConflictOfInterest)));

    // Verifier is also beneficiary
    let res_beneficiary = s.client.try_create_campaign(
        &s.creator,
        &s.verifier,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &future,
        &vec![&s.env, 100],
    );
    assert_eq!(res_beneficiary, Err(Ok(Error::ConflictOfInterest)));
}

#[test]
fn rejects_bad_milestones_and_deadline() {
    let s = Setup::new();
    let uri = String::from_str(&s.env, "ipfs://x");
    let future = s.env.ledger().timestamp() + DAY;

    let empty = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &future,
        &vec![&s.env],
    );
    assert_eq!(empty, Err(Ok(Error::InvalidMilestones)));

    let negative = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &future,
        &vec![&s.env, 100, -5],
    );
    assert_eq!(negative, Err(Ok(Error::InvalidMilestones)));

    let past = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &s.env.ledger().timestamp(),
        &vec![&s.env, 100],
    );
    assert_eq!(past, Err(Ok(Error::DeadlineInPast)));
}

#[test]
fn rejects_invalid_metadata_uri() {
    let s = Setup::new();
    let future = s.env.ledger().timestamp() + DAY;

    // Empty metadata URI should fail with InvalidMetadataUri
    let empty_uri = String::from_str(&s.env, "");
    let res_empty = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &empty_uri,
        &future,
        &vec![&s.env, 100],
    );
    assert_eq!(res_empty, Err(Ok(Error::InvalidMetadataUri)));

    // 501 bytes should fail with InvalidMetadataUri
    let long_str = "a".repeat(501);
    let long_uri = String::from_str(&s.env, &long_str);
    let res_long = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &long_uri,
        &future,
        &vec![&s.env, 100],
    );
    assert_eq!(res_long, Err(Ok(Error::InvalidMetadataUri)));

    // Exact limit 500 bytes should succeed
    let max_str = "a".repeat(500);
    let max_uri = String::from_str(&s.env, &max_str);
    let ok_res = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &max_uri,
        &future,
        &vec![&s.env, 100],
    );
    assert!(ok_res.is_ok());

    // Valid IPFS URI succeeds
    let ipfs_uri = String::from_str(&s.env, "ipfs://bafybeicg2gg33zrqb33rqd6dffq72u7i7743rqd6d");
    let ok_ipfs = s.client.try_create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &ipfs_uri,
        &future,
        &vec![&s.env, 100],
    );
    assert!(ok_ipfs.is_ok());

    // create_campaign_with_due_dates also validates metadata_uri
    let res_due_empty = s.client.try_create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &empty_uri,
        &future,
        &vec![&s.env, 100],
        &vec![&s.env, future - 10],
    );
    assert_eq!(res_due_empty, Err(Ok(Error::InvalidMetadataUri)));

    let res_due_long = s.client.try_create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &long_uri,
        &future,
        &vec![&s.env, 100],
        &vec![&s.env, future - 10],
    );
    assert_eq!(res_due_long, Err(Ok(Error::InvalidMetadataUri)));
}

fn has_released_event(s: &Setup) -> bool {
    use soroban_sdk::{Symbol, TryFromVal, symbol_short, xdr::ContractEventBody};

    s.env
        .events()
        .all()
        .filter_by_contract(&s.client.address)
        .events()
        .iter()
        .any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            !body.topics.is_empty()
                && Symbol::try_from_val(&s.env, &body.topics[0]) == Ok(symbol_short!("released"))
        })
}

#[test]
fn rejects_invalid_proof_uri() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    s.client.donate(&donor, &id, &1000);

    // Empty proof URI should fail with InvalidProofUri and emit no MilestoneReleased event
    let empty_proof = String::from_str(&s.env, "");
    let res_empty = s.client.try_approve_milestone(&id, &empty_proof);
    assert_eq!(res_empty, Err(Ok(Error::InvalidProofUri)));
    assert!(!has_released_event(&s));

    // 501 bytes should fail with InvalidProofUri
    let long_str = "p".repeat(501);
    let long_proof = String::from_str(&s.env, &long_str);
    let res_long = s.client.try_approve_milestone(&id, &long_proof);
    assert_eq!(res_long, Err(Ok(Error::InvalidProofUri)));

    // Exact limit 500 bytes should succeed (releases milestone 0: 300)
    let max_str = "p".repeat(500);
    let max_proof = String::from_str(&s.env, &max_str);
    let ok_res = s.client.try_approve_milestone(&id, &max_proof);
    assert_eq!(ok_res, Ok(Ok(300)));

    // Valid IPFS URI should succeed (releases milestone 1: 300)
    let ipfs_proof = String::from_str(
        &s.env,
        "ipfs://bafybeicg2gg33zrqb33rqd6dffq72u7i7743rqd6dffq72u7i7743rqd6d",
    );
    let ok_ipfs = s.client.try_approve_milestone(&id, &ipfs_proof);
    assert_eq!(ok_ipfs, Ok(Ok(300)));

    // Valid HTTPS URI should succeed (releases milestone 2: 400)
    let https_proof = String::from_str(&s.env, "https://aidline.org/proofs/milestone-3.pdf");
    let ok_https = s.client.try_approve_milestone(&id, &https_proof);
    assert_eq!(ok_https, Ok(Ok(400)));
}

#[test]
fn rejects_empty_proof_uri_for_multisig_and_challenge_window() {
    let s = Setup::new();
    let v2 = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &v2);

    let deadline = s.env.ledger().timestamp() + 30 * DAY;
    let milestones = vec![&s.env, 300, 300, 400];
    let donor = s.donor(2000);
    let empty_proof = String::from_str(&s.env, "");

    let id_ms = s.client.create_multisig_campaign(
        &s.creator,
        &s.beneficiary,
        &vec![&s.env, s.verifier.clone(), v2],
        &1,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://ms-empty-proof"),
        &deadline,
        &milestones,
    );
    s.client.donate(&donor, &id_ms, &1000);
    assert_eq!(
        s.client
            .try_approve_milestone_multisig(&id_ms, &s.verifier, &empty_proof),
        Err(Ok(Error::InvalidProofUri))
    );

    let id_cw = s.client.create_campaign_challenge_window(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://cw-empty-proof"),
        &deadline,
        &milestones,
        &DAY,
    );
    s.client.donate(&donor, &id_cw, &1000);
    assert_eq!(
        s.client
            .try_propose_milestone_approval(&id_cw, &s.verifier, &empty_proof),
        Err(Ok(Error::InvalidProofUri))
    );

    assert!(!has_released_event(&s));
}

#[test]
#[should_panic(expected = "proof_uri must not be empty")]
fn milestone_released_publish_rejects_empty_proof_uri() {
    let s = Setup::new();
    let empty_proof = String::from_str(&s.env, "");
    s.env.as_contract(&s.client.address, || {
        crate::events::MilestoneReleased {
            campaign_id: 0,
            index: 0,
            amount: 300,
            fee: 0,
            net_transferred: 300,
            proof_uri: empty_proof,
            cumulative_released: 300,
            is_completed: false,
        }
        .publish(&s.env);
    });
}

#[test]
fn donations_are_held_in_escrow() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(500);

    s.client.donate(&donor, &id, &200);
    s.client.donate(&donor, &id, &100);

    assert_eq!(s.token.balance(&donor), 200);
    assert_eq!(s.token.balance(&s.client.address), 300);
    assert_eq!(s.client.contribution_of(&id, &donor), 300);
    assert_eq!(s.client.get_campaign(&id).raised, 300);
}

#[test]
fn donation_accepts_partial_amount_when_passing_goal() {
    let s = Setup::new();
    let id = s.campaign(); // goal 1000
    let donor = s.donor(2000);

    // Donating 1500 to a 1000-goal campaign accepts 1000, transfers only 1000, returns 1000
    let accepted = s.client.donate(&donor, &id, &1500);
    assert_eq!(accepted, 1000);
    assert_eq!(s.token.balance(&donor), 1000);
    assert_eq!(s.token.balance(&s.client.address), 1000);
    assert_eq!(s.client.get_campaign(&id).raised, 1000);
    assert_eq!(s.client.contribution_of(&id, &donor), 1000);

    // Fully funded campaign now rejects subsequent donations
    assert_eq!(
        s.client.try_donate(&donor, &id, &10),
        Err(Ok(Error::GoalExceeded))
    );
    assert_eq!(
        s.client.try_donate(&donor, &id, &0),
        Err(Ok(Error::InvalidAmount))
    );
}

#[test]
fn donation_partial_acceptance_with_existing_raised() {
    let s = Setup::new();
    let id = s.campaign(); // goal 1000
    let donor_a = s.donor(1000);
    let donor_b = s.donor(1000);

    // Donor A donates 700 (exact)
    let accepted_a = s.client.donate(&donor_a, &id, &700);
    assert_eq!(accepted_a, 700);
    assert_eq!(s.token.balance(&donor_a), 300);

    // Donor B offers 500 when only 300 is needed
    let accepted_b = s.client.donate(&donor_b, &id, &500);
    assert_eq!(accepted_b, 300);
    assert_eq!(s.token.balance(&donor_b), 700); // only 300 deducted
    assert_eq!(s.client.get_campaign(&id).raised, 1000);
    assert_eq!(s.client.contribution_of(&id, &donor_b), 300);

    // Now campaign is fully funded, rejects any further donations
    let donor_c = s.donor(100);
    assert_eq!(
        s.client.try_donate(&donor_c, &id, &50),
        Err(Ok(Error::GoalExceeded))
    );
}

#[test]
fn milestones_release_in_order_and_complete() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    s.client.donate(&donor, &id, &1000);

    assert_eq!(s.client.approve_milestone(&id, &s.proof()), 300);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.approve_milestone(&id, &s.proof()), 300);
    assert_eq!(s.client.approve_milestone(&id, &s.proof()), 400);

    let c = s.client.get_campaign(&id);
    assert_eq!(s.token.balance(&s.beneficiary), 1000);
    assert_eq!(c.released, 1000);
    assert_eq!(c.status, CampaignStatus::Completed);
    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::CampaignNotActive))
    );
}

#[test]
fn milestone_needs_enough_funds() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    s.client.donate(&donor, &id, &299);

    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::MilestoneNotFunded))
    );
}

#[test]
fn removed_verifier_cannot_approve() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    s.client.donate(&donor, &id, &1000);
    s.client.remove_verifier(&s.admin, &s.verifier);

    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::NotVerifier))
    );
}

#[test]
fn cancelled_campaign_refunds_unreleased_pro_rata() {
    let s = Setup::new();
    let id = s.campaign();
    let alice = s.donor(1000);
    let bob = s.donor(1000);
    s.client.donate(&alice, &id, &600);
    s.client.donate(&bob, &id, &400);
    s.client.approve_milestone(&id, &s.proof()); // 300 released, 700 left

    s.client.cancel_campaign(&s.creator, &id);

    assert_eq!(s.client.refund(&alice, &id), 420);
    assert_eq!(s.client.refund(&bob, &id), 280);
    assert_eq!(s.token.balance(&s.client.address), 0);
    assert_eq!(
        s.client.try_refund(&alice, &id),
        Err(Ok(Error::NothingToRefund))
    );
}

#[test]
fn expired_campaign_allows_refund_and_blocks_activity() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    s.client.donate(&donor, &id, &500);

    assert_eq!(
        s.client.try_refund(&donor, &id),
        Err(Ok(Error::RefundNotAvailable))
    );

    s.pass_deadline();
    assert_eq!(
        s.client.try_donate(&donor, &id, &10),
        Err(Ok(Error::CampaignExpired))
    );
    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::CampaignExpired))
    );
    assert_eq!(s.client.refund(&donor, &id), 500);
    assert_eq!(s.token.balance(&donor), 1000);
}

#[test]
fn refund_pro_rata_overflow_returns_invalid_amount() {
    let s = Setup::new();
    let donor1_amount: i128 = 2_000_000_000_000_000_000_000_000_000_000;
    let milestones = vec![&s.env, donor1_amount, donor1_amount];
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://overflow-refund"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &milestones,
    );

    let donor1 = s.donor(donor1_amount);
    let donor2 = s.donor(MIN_DONATION_AMOUNT);

    s.client.donate(&donor1, &id, &donor1_amount);
    s.client.donate(&donor2, &id, &MIN_DONATION_AMOUNT);

    s.client.cancel_campaign(&s.creator, &id);

    // donor1: contributed = donor1_amount, unreleased = donor1_amount + MIN_DONATION_AMOUNT.
    // contributed * unreleased overflows i128::MAX -> returns Err(Ok(Error::InvalidAmount))
    assert_eq!(
        s.client.try_refund(&donor1, &id),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        s.client.try_refund_for(&donor1, &id),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(s.client.refundable_amount(&id, &donor1), 0);

    // donor2: contributed = MIN_DONATION_AMOUNT, unreleased = donor1_amount + MIN_DONATION_AMOUNT.
    // MIN_DONATION_AMOUNT * (donor1_amount + MIN_DONATION_AMOUNT) does not overflow -> succeeds
    let refunded2 = s.client.refund(&donor2, &id);
    assert_eq!(refunded2, MIN_DONATION_AMOUNT);
}

// ─── Issue #169: Unfunded campaign cancellation & storage cleanup ────────────

#[test]
fn creator_can_cancel_unfunded_campaign_and_clean_up_storage() {
    use crate::types::DataKey;

    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 200);
    let now = s.env.ledger().timestamp();
    let due_dates = vec![&s.env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &v,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://mistake"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );
    assert_eq!(s.client.milestone_due_dates(&id), due_dates);

    // Creator cancels immediately with raised == 0
    s.client.cancel_campaign(&s.creator, &id);
    assert!(!s.env.events().all().events().is_empty());

    let c = s.client.get_campaign(&id);
    assert_eq!(c.status, CampaignStatus::Cancelled);
    assert_eq!(c.raised, 0);

    // Orphaned milestone due date and auxiliary records are removed
    assert!(s.client.milestone_due_dates(&id).is_empty());
    let (has_due_dates, has_start) = s.env.as_contract(&s.client.address, || {
        (
            s.env
                .storage()
                .persistent()
                .has(&DataKey::MilestoneDueDates(id)),
            s.env
                .storage()
                .persistent()
                .has(&DataKey::CampaignStart(id)),
        )
    });
    assert!(!has_due_dates);
    assert!(!has_start);

    // No refunds can be claimed
    let stranger = Address::generate(&s.env);
    assert_eq!(s.client.refundable_amount(&id, &stranger), 0);
    assert_eq!(
        s.client.try_refund(&stranger, &id),
        Err(Ok(Error::NothingToRefund))
    );

    // Verifier assignment was closed so they can deregister and withdraw bond
    s.client.deregister_verifier(&v, &v);
    assert_eq!(s.client.withdraw_bond(&v), 200);
}

#[test]
fn cancelling_funded_campaign_uses_standard_refund_flow() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(500);
    s.client.donate(&donor, &id, &500);

    s.client.cancel_campaign(&s.creator, &id);
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);
    assert_eq!(s.client.refundable_amount(&id, &donor), 500);
    assert_eq!(s.client.refund(&donor, &id), 500);
}

// ─── Campaign archiving tests ─────────────────────────────────────────────────

#[test]
fn archive_campaign_cleans_completed_campaign_storage() {
    use crate::types::DataKey;

    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    s.client.approve_milestone(&id, &s.proof());
    s.client.approve_milestone(&id, &s.proof());
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Completed);

    s.client.archive_campaign(&id);
    assert!(!s.env.events().all().events().is_empty());

    assert_eq!(
        s.client.try_get_campaign(&id),
        Err(Ok(Error::CampaignNotFound))
    );
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotFound))
    );

    let (has_campaign, has_donors, has_start, has_approvals, has_proofs, has_contribution) =
        s.env.as_contract(&s.client.address, || {
            let p = s.env.storage().persistent();
            (
                p.has(&DataKey::Campaign(id)),
                p.has(&DataKey::CampaignDonors(id)),
                p.has(&DataKey::CampaignStart(id)),
                p.has(&DataKey::MilestoneApprovals(id, 0)),
                p.has(&DataKey::MilestoneApprovalProofs(id, 0)),
                p.has(&DataKey::Contribution(id, donor.clone())),
            )
        });
    assert!(!has_campaign);
    assert!(!has_donors);
    assert!(!has_start);
    assert!(!has_approvals);
    assert!(!has_proofs);
    assert!(!has_contribution);
}

#[test]
fn archive_campaign_rejects_active_and_expired_campaigns() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(500);
    s.client.donate(&donor, &id, &500);

    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );

    // Even after deadline expiry, an uncancelled active campaign remains refundable
    // and cannot be archived.
    s.pass_deadline();
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );
    assert_eq!(s.client.refund(&donor, &id), 500);
}

#[test]
fn archive_campaign_cancelled_requires_full_refunds_then_cleans_storage() {
    use crate::types::DataKey;

    let s = Setup::new();
    let id = s.campaign();
    let alice = s.donor(600);
    let bob = s.donor(400);
    s.client.donate(&alice, &id, &600);
    s.client.donate(&bob, &id, &400);
    s.client.cancel_campaign(&s.creator, &id);

    // Fails while donors still have unclaimed refunds.
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );

    // Fails after only partial refunds.
    assert_eq!(s.client.refund(&alice, &id), 600);
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );

    // Succeeds once all refunds are claimed.
    assert_eq!(s.client.refund(&bob, &id), 400);
    s.client.archive_campaign(&id);

    assert_eq!(
        s.client.try_get_campaign(&id),
        Err(Ok(Error::CampaignNotFound))
    );
    let has_campaign = s.env.as_contract(&s.client.address, || {
        s.env.storage().persistent().has(&DataKey::Campaign(id))
    });
    assert!(!has_campaign);
}

#[test]
fn archive_campaign_blocks_while_streams_or_sponsor_pools_unsettled() {
    let s = Setup::new();
    let id = s.client.create_campaign_with_streams(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://stream-archive"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 1_000],
        &vec![&s.env, 10],
    );
    let sponsor = s.donor(2_000_000);
    s.client
        .deposit_sponsor_pool(&sponsor, &id, &5_000, &1_000_000);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Completed);

    // Blocked while stream is unclaimed and sponsor pool is unreturned.
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + 10 * DAY);
    assert_eq!(s.client.claim_streamed(&id), 1_000);

    // Still blocked until sponsor pool is returned.
    assert_eq!(
        s.client.try_archive_campaign(&id),
        Err(Ok(Error::CampaignNotActive))
    );

    assert_eq!(s.client.return_sponsor_pool(&sponsor, &id), 1_000_000);
    s.client.archive_campaign(&id);
    assert_eq!(
        s.client.try_get_campaign(&id),
        Err(Ok(Error::CampaignNotFound))
    );
}

#[test]
fn get_campaign_status_matches_lifecycle_states_and_saves_budget() {
    let s = Setup::new();
    let id_active = s.campaign();
    let id_completed = s.campaign();
    let id_cancelled = s.campaign();

    // Active status matches full campaign read.
    assert_eq!(
        s.client.get_campaign_status(&id_active),
        CampaignStatus::Active
    );
    assert_eq!(
        s.client.get_campaign_status(&id_active),
        s.client.get_campaign(&id_active).status
    );

    // Completed status after all milestones are released.
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id_completed, &1_000);
    s.client.approve_milestone(&id_completed, &s.proof());
    s.client.approve_milestone(&id_completed, &s.proof());
    s.client.approve_milestone(&id_completed, &s.proof());
    assert_eq!(
        s.client.get_campaign_status(&id_completed),
        CampaignStatus::Completed
    );
    assert_eq!(
        s.client.get_campaign_status(&id_completed),
        s.client.get_campaign(&id_completed).status
    );

    // Cancelled status after creator cancellation.
    s.client.cancel_campaign(&s.creator, &id_cancelled);
    assert_eq!(
        s.client.get_campaign_status(&id_cancelled),
        CampaignStatus::Cancelled
    );
    assert_eq!(
        s.client.get_campaign_status(&id_cancelled),
        s.client.get_campaign(&id_cancelled).status
    );

    // Non-existent campaign returns CampaignNotFound.
    assert_eq!(
        s.client.try_get_campaign_status(&999),
        Err(Ok(Error::CampaignNotFound))
    );

    // Stored status remains Active after deadline passes (unlike effective_status).
    s.pass_deadline();
    assert_eq!(
        s.client.get_campaign_status(&id_active),
        s.client.get_campaign(&id_active).status
    );
    assert_eq!(
        s.client.effective_status(&id_active),
        CampaignStatus::Expired
    );

    // Legacy fallback when the bitmap entry is absent still resolves status.
    s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .remove(&crate::types::DataKey::CampaignStatus(id_completed));
    });
    assert_eq!(
        s.client.get_campaign_status(&id_completed),
        CampaignStatus::Completed
    );

    // Archived campaigns remove their status bitmap and return CampaignNotFound.
    s.client.archive_campaign(&id_cancelled);
    assert_eq!(
        s.client.try_get_campaign_status(&id_cancelled),
        Err(Ok(Error::CampaignNotFound))
    );

    // Reading the bitmap consumes strictly less CPU and memory than full struct load.
    s.env.cost_estimate().budget().reset_default();
    let _ = s.client.get_campaign_status(&id_active);
    let status_cpu = s.env.cost_estimate().budget().cpu_instruction_cost();
    let status_mem = s.env.cost_estimate().budget().memory_bytes_cost();

    s.env.cost_estimate().budget().reset_default();
    let _ = s.client.get_campaign(&id_active);
    let full_cpu = s.env.cost_estimate().budget().cpu_instruction_cost();
    let full_mem = s.env.cost_estimate().budget().memory_bytes_cost();

    assert!(
        status_cpu < full_cpu,
        "expected status CPU ({status_cpu}) < full campaign CPU ({full_cpu})"
    );
    assert!(
        status_mem < full_mem,
        "expected status memory ({status_mem}) < full campaign memory ({full_mem})"
    );
}

#[test]
fn rejects_zero_negative_empty_and_oversized_milestone_vectors() {
    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let future = now + 30 * DAY;
    let uri = String::from_str(&s.env, "ipfs://milestone-bounds");

    // Zero at index 0, zero at end of 2, zero at index 2 of 3, and negative amounts.
    let bad_vectors = [
        vec![&s.env],
        vec![&s.env, 0],
        vec![&s.env, 100, 0],
        vec![&s.env, 100, 200, 0],
        vec![&s.env, -50],
        vec![&s.env, 100, -1],
    ];

    for milestones in bad_vectors.iter() {
        assert_eq!(
            s.client.try_create_campaign(
                &s.creator,
                &s.beneficiary,
                &s.verifier,
                &s.token.address,
                &CampaignKind::Climate,
                &uri,
                &future,
                milestones,
            ),
            Err(Ok(Error::InvalidMilestones))
        );

        let mut due_dates = soroban_sdk::Vec::new(&s.env);
        for i in 0..milestones.len() {
            due_dates.push_back(now + ((i as u64) + 1) * DAY);
        }
        assert_eq!(
            s.client.try_create_campaign_with_due_dates(
                &s.creator,
                &s.beneficiary,
                &s.verifier,
                &s.token.address,
                &CampaignKind::Climate,
                &uri,
                &future,
                milestones,
                &due_dates,
            ),
            Err(Ok(Error::InvalidMilestones))
        );
    }

    // 20 milestones (exact MAX_MILESTONES) succeeds, 21 milestones is rejected.
    let mut twenty_milestones = soroban_sdk::Vec::new(&s.env);
    let mut twenty_dates = soroban_sdk::Vec::new(&s.env);
    for i in 0..20u64 {
        twenty_milestones.push_back(100);
        twenty_dates.push_back(now + (i + 1) * DAY);
    }
    assert!(
        s.client
            .try_create_campaign(
                &s.creator,
                &s.beneficiary,
                &s.verifier,
                &s.token.address,
                &CampaignKind::Climate,
                &uri,
                &future,
                &twenty_milestones,
            )
            .is_ok()
    );

    twenty_milestones.push_back(100);
    twenty_dates.push_back(now + 21 * DAY);
    assert_eq!(
        s.client.try_create_campaign(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Climate,
            &uri,
            &future,
            &twenty_milestones,
        ),
        Err(Ok(Error::InvalidMilestones))
    );
    assert_eq!(
        s.client.try_create_campaign_with_due_dates(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Climate,
            &uri,
            &future,
            &twenty_milestones,
            &twenty_dates,
        ),
        Err(Ok(Error::InvalidMilestones))
    );
}

#[test]
fn test_max_milestones_bound_across_campaign_types() {
    let s = Setup::new();
    let uri = String::from_str(&s.env, "ipfs://max-milestones-bound");
    let future = s.env.ledger().timestamp() + 30 * DAY;

    let mut twenty = soroban_sdk::Vec::new(&s.env);
    for _ in 0..20 {
        twenty.push_back(100);
    }
    let mut twenty_one = twenty.clone();
    twenty_one.push_back(100);

    // 1. Standard campaign
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &uri,
        &future,
        &twenty,
    );
    assert_eq!(s.client.get_campaign(&id).milestones.len(), 20);
    assert_eq!(
        s.client.try_create_campaign(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &uri,
            &future,
            &twenty_one,
        ),
        Err(Ok(Error::InvalidMilestones))
    );

    // 2. Stretch campaign (15 base + 5 stretch = 20 succeeds; 15 + 6 = 21 fails)
    let mut base = soroban_sdk::Vec::new(&s.env);
    for _ in 0..15 {
        base.push_back(100);
    }
    let mut stretch_five = soroban_sdk::Vec::new(&s.env);
    for _ in 0..5 {
        stretch_five.push_back(100);
    }
    let mut stretch_six = stretch_five.clone();
    stretch_six.push_back(100);

    let stretch_id = s.client.create_campaign_with_stretch(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &uri,
        &future,
        &base,
        &stretch_five,
    );
    assert_eq!(s.client.get_campaign(&stretch_id).milestones.len(), 20);
    assert_eq!(
        s.client.try_create_campaign_with_stretch(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Climate,
            &uri,
            &future,
            &base,
            &stretch_six,
        ),
        Err(Ok(Error::InvalidMilestones))
    );

    // 3. Multisig campaign
    let verifiers = vec![&s.env, s.verifier.clone()];
    let ms_id = s.client.create_multisig_campaign(
        &s.creator,
        &s.beneficiary,
        &verifiers,
        &1,
        &s.token.address,
        &CampaignKind::Emergency,
        &uri,
        &future,
        &twenty,
    );
    assert_eq!(s.client.get_campaign(&ms_id).milestones.len(), 20);
    assert_eq!(
        s.client.try_create_multisig_campaign(
            &s.creator,
            &s.beneficiary,
            &verifiers,
            &1,
            &s.token.address,
            &CampaignKind::Emergency,
            &uri,
            &future,
            &twenty_one,
        ),
        Err(Ok(Error::InvalidMilestones))
    );

    // 4. Challenge window campaign
    let cw_id = s.client.create_campaign_challenge_window(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &uri,
        &future,
        &twenty,
        &DAY,
    );
    assert_eq!(s.client.get_campaign(&cw_id).milestones.len(), 20);
    assert_eq!(
        s.client.try_create_campaign_challenge_window(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &uri,
            &future,
            &twenty_one,
            &DAY,
        ),
        Err(Ok(Error::InvalidMilestones))
    );
}

#[test]
fn archive_campaign_deletes_campaign_pledges_only() {
    let s = Setup::new();
    let id0 = s.campaign();
    let id1 = s.campaign();
    let donor = s.donor(1_000);
    let pledger = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token
        .approve(&pledger, &s.client.address, &1_000, &expiry);

    let pledge0 = s.client.create_pledge(&pledger, &id0, &300);
    let pledge1 = s.client.create_pledge(&pledger, &id1, &300);
    assert!(s.client.get_pledge(&pledge0).is_some());
    assert!(s.client.get_pledge(&pledge1).is_some());

    s.client.donate(&donor, &id0, &1_000);
    s.client.approve_milestone(&id0, &s.proof());
    s.client.approve_milestone(&id0, &s.proof());
    s.client.approve_milestone(&id0, &s.proof());
    assert_eq!(
        s.client.get_campaign(&id0).status,
        CampaignStatus::Completed
    );

    s.client.archive_campaign(&id0);
    assert_eq!(s.client.get_pledge(&pledge0), None);
    assert!(s.client.get_pledge(&pledge1).is_some());
}

#[test]
fn create_campaign_with_options_combines_multisig_split_due_dates_and_challenge_window() {
    let s = Setup::new();
    let v2 = Address::generate(&s.env);
    let v3 = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &v2);
    s.client.add_verifier(&s.admin, &v3);

    let b1 = Address::generate(&s.env);
    let b2 = Address::generate(&s.env);
    let beneficiaries = vec![
        &s.env,
        crate::Beneficiary {
            to: b1.clone(),
            bps: 7_000,
        },
        crate::Beneficiary {
            to: b2.clone(),
            bps: 3_000,
        },
    ];

    let now = s.env.ledger().timestamp();
    let deadline = now + 30 * DAY;
    let due_dates = vec![&s.env, now + 5 * DAY, now + 10 * DAY];
    let milestones = vec![&s.env, 400, 600];

    let options = crate::CampaignOptions {
        verifiers: vec![&s.env, s.verifier.clone(), v2.clone(), v3],
        threshold: 2,
        beneficiaries,
        due_dates: due_dates.clone(),
        stretch_milestones: soroban_sdk::Vec::new(&s.env),
        stream_days: soroban_sdk::Vec::new(&s.env),
        min_donation: 50,
        approval_cooldown: 0,
        challenge_window: 2 * DAY,
    };

    let id = s.client.create_campaign_with_options(
        &s.creator,
        &b1,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://composable"),
        &deadline,
        &milestones,
        &options,
    );

    let c = s.client.get_campaign(&id);
    assert_eq!(c.threshold, 2);
    assert_eq!(c.verifiers.len(), 3);
    assert_eq!(c.beneficiary, b1);
    assert_eq!(c.min_donation, 50);
    assert_eq!(s.client.get_beneficiaries(&id).len(), 2);
    assert_eq!(s.client.milestone_due_dates(&id), due_dates);
    assert_eq!(s.client.challenge_window(&id), 2 * DAY);

    let donor = s.donor(1_000);
    assert_eq!(
        s.client.try_donate(&donor, &id, &20),
        Err(Ok(Error::BelowMinDonation))
    );
    s.client.donate(&donor, &id, &1_000);

    // 1st verifier approval does not reach 2-of-3 threshold yet.
    assert_eq!(
        s.client
            .propose_milestone_approval(&id, &s.verifier, &s.proof()),
        0
    );
    assert!(s.client.pending_approval(&id).is_none());

    // 2nd verifier approval creates a pending challenge-window proposal.
    assert_eq!(s.client.propose_milestone_approval(&id, &v2, &s.proof()), 0);
    assert!(s.client.pending_approval(&id).is_some());
    assert_eq!(s.token.balance(&b1), 0);
    assert_eq!(s.token.balance(&b2), 0);

    // Finalizing after the challenge window pays split beneficiaries (70% / 30% of 400).
    s.env.ledger().set_timestamp(now + 2 * DAY);
    assert_eq!(s.client.finalize_milestone(&id), 400);
    assert_eq!(s.token.balance(&b1), 280);
    assert_eq!(s.token.balance(&b2), 120);
}

#[test]
fn create_campaign_with_options_atomic_validation_leaves_no_partial_state() {
    let s = Setup::new();
    let before_count = s.client.campaign_count();
    let stats_before = s.client.get_verifier_stats(&s.verifier);
    let now = s.env.ledger().timestamp();

    let options = crate::CampaignOptions {
        verifiers: vec![&s.env, s.verifier.clone()],
        threshold: 1,
        beneficiaries: soroban_sdk::Vec::new(&s.env),
        due_dates: vec![&s.env, now + 5 * DAY],
        stretch_milestones: soroban_sdk::Vec::new(&s.env),
        stream_days: soroban_sdk::Vec::new(&s.env),
        min_donation: 0,
        approval_cooldown: 0,
        challenge_window: crate::MAX_CHALLENGE_WINDOW + 1,
    };

    assert_eq!(
        s.client.try_create_campaign_with_options(
            &s.creator,
            &s.beneficiary,
            &s.token.address,
            &CampaignKind::Climate,
            &String::from_str(&s.env, "ipfs://invalid-window"),
            &(now + 30 * DAY),
            &vec![&s.env, 500],
            &options,
        ),
        Err(Ok(Error::InvalidChallengeWindow))
    );
    assert_eq!(s.client.campaign_count(), before_count);
    assert_eq!(s.client.get_verifier_stats(&s.verifier), stats_before);
}
