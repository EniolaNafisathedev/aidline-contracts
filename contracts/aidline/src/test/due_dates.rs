use super::*;

// ─── Issue #26 Tests: Per-milestone due dates ────────────────────────────────

#[test]
fn due_date_refunds_do_not_cancel_campaign() {
    let s = Setup::new();
    let env = &s.env;

    let now = env.ledger().timestamp();
    let due_dates = vec![env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(env, "ipfs://due-dates"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );

    let donor_a = s.donor(500);
    let donor_b = s.donor(500);

    s.client.donate(&donor_a, &id, &500);
    s.client.donate(&donor_b, &id, &500);

    s.client.approve_milestone(&id, &s.proof()); // 300 released

    // Advance past first milestone due date, into second milestone window.
    env.ledger().set_timestamp(now + 21 * DAY);

    // Milestone 1 is now overdue, refunds become available.
    let refund_a = s.client.refund(&donor_a, &id);
    assert_eq!(refund_a, 350); // 500 * 700 / 1000

    let c = s.client.get_campaign(&id);
    assert_eq!(c.status, CampaignStatus::Cancelled);
    assert_eq!(c.raised, 1000);
    assert_eq!(c.released, 300);

    let refund_b = s.client.refund(&donor_b, &id);
    assert_eq!(refund_b, 350);

    let c2 = s.client.get_campaign(&id);
    assert_eq!(c2.status, CampaignStatus::Cancelled);
    assert_eq!(c2.raised, 1000);
    assert_eq!(c2.released, 300);

    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::CampaignNotActive))
    );
}

#[test]
fn overdue_refunds_path_independent_with_three_donors() {
    let s = Setup::new();
    let env = &s.env;

    let now = env.ledger().timestamp();
    let due_dates = vec![env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(env, "ipfs://asymm-refunds"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );

    let donor_a = s.donor(200);
    let donor_b = s.donor(300);
    let donor_c = s.donor(500);

    s.client.donate(&donor_a, &id, &200);
    s.client.donate(&donor_b, &id, &300);
    s.client.donate(&donor_c, &id, &500);

    s.client.approve_milestone(&id, &s.proof()); // 300 released

    // Advance time past milestone 1 due date
    env.ledger().set_timestamp(now + 21 * DAY);

    // Donor C refunds first
    let refund_c = s.client.refund(&donor_c, &id);
    assert_eq!(refund_c, 350); // 500 * 700 / 1000

    // Campaign transitioned to Cancelled and totals remain immutable
    let c = s.client.get_campaign(&id);
    assert_eq!(c.status, CampaignStatus::Cancelled);
    assert_eq!(c.raised, 1000);
    assert_eq!(c.released, 300);

    // Donor A refunds second
    let refund_a = s.client.refund(&donor_a, &id);
    assert_eq!(refund_a, 140); // 200 * 700 / 1000

    // Donor B refunds third
    let refund_b = s.client.refund(&donor_b, &id);
    assert_eq!(refund_b, 210); // 300 * 700 / 1000

    // Sum of all refunds equals raised - released
    assert_eq!(refund_a + refund_b + refund_c, 700);
    assert_eq!(refund_a + refund_b + refund_c + c.released, c.raised);

    // approve_milestone is rejected on cancelled campaign
    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::CampaignNotActive))
    );
}

#[test]
fn overdue_milestone_blocks_new_donations_sponsor_pools_and_pledges() {
    let s = Setup::new();
    let env = &s.env;

    let now = env.ledger().timestamp();
    let due_dates = vec![env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(env, "ipfs://due-dates-overdue"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );

    let donor_a = s.donor(500);
    let donor_b = s.donor(500);
    let sponsor = s.donor(1_000_000);
    let pledger = s.donor(500);

    // Initial donation succeeds before milestone is overdue
    s.client.donate(&donor_a, &id, &200);

    // Advance time past milestone 0 due date
    env.ledger().set_timestamp(now + 11 * DAY);

    // New donation fails with MilestoneOverdue
    assert_eq!(
        s.client.try_donate(&donor_b, &id, &200),
        Err(Ok(Error::MilestoneOverdue))
    );

    // Deposit sponsor pool fails with MilestoneOverdue
    assert_eq!(
        s.client
            .try_deposit_sponsor_pool(&sponsor, &id, &1_000, &1_000_000),
        Err(Ok(Error::MilestoneOverdue))
    );

    // Create pledge fails with MilestoneOverdue
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledger, &s.client.address, &500, &expiry);
    assert_eq!(
        s.client.try_create_pledge(&pledger, &id, &500),
        Err(Ok(Error::MilestoneOverdue))
    );

    // Existing donor can still refund
    let refunded = s.client.refund(&donor_a, &id);
    assert_eq!(refunded, 200);
}

#[test]
fn create_campaign_with_due_dates_rejects_due_dates_exceeding_deadline() {
    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let milestones = vec![&s.env, 300, 700];

    let count_before = s.client.campaign_count();

    // 1. Due date exceeding deadline (deadline = now + 10 * DAY, due_date = now + 15 * DAY) fails
    let late_dates = vec![&s.env, now + 5 * DAY, now + 15 * DAY];
    assert_eq!(
        s.client.try_create_campaign_with_due_dates(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &String::from_str(&s.env, "ipfs://late-due"),
            &(now + 10 * DAY),
            &milestones,
            &late_dates,
        ),
        Err(Ok(Error::InvalidMilestones))
    );

    // 2. Due date = deadline + 1 fails
    let deadline = now + 10 * DAY;
    let over_by_one = vec![&s.env, now + 5 * DAY, deadline + 1];
    assert_eq!(
        s.client.try_create_campaign_with_due_dates(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &String::from_str(&s.env, "ipfs://over-by-one"),
            &deadline,
            &milestones,
            &over_by_one,
        ),
        Err(Ok(Error::InvalidMilestones))
    );

    // 3. Due date equal to deadline succeeds
    let exact_deadline_dates = vec![&s.env, now + 5 * DAY, deadline];
    let res = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://exact-deadline-due"),
        &deadline,
        &milestones,
        &exact_deadline_dates,
    );
    assert_eq!(s.client.campaign_count(), count_before + 1);
    assert_eq!(s.client.milestone_due_dates(&res), exact_deadline_dates);
}

#[test]
fn completing_campaign_removes_milestone_due_dates_storage() {
    use crate::storage;
    use crate::types::DataKey;

    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let deadline = now + 30 * DAY;
    let due_dates = vec![&s.env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://complete-due-cleanup"),
        &deadline,
        &milestones,
        &due_dates,
    );

    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    // First milestone keeps due dates alive for the remaining milestone.
    s.client.approve_milestone(&id, &s.proof());
    let still_present = s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .has(&DataKey::MilestoneDueDates(id))
    });
    assert!(still_present);

    // Completing the final milestone removes due dates from persistent storage.
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Completed);

    let (has_key, stored_due_dates) = s.env.as_contract(&s.client.address, || {
        (
            s.env
                .storage()
                .persistent()
                .has(&DataKey::MilestoneDueDates(id)),
            storage::milestone_due_dates(&s.env, id, deadline),
        )
    });
    assert!(!has_key);
    assert!(stored_due_dates.is_none());
    assert!(s.client.milestone_due_dates(&id).is_empty());
}

#[test]
fn cancelling_funded_campaign_removes_milestone_due_dates_storage() {
    use crate::storage;
    use crate::types::DataKey;

    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let deadline = now + 30 * DAY;
    let due_dates = vec![&s.env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://cancel-due-cleanup"),
        &deadline,
        &milestones,
        &due_dates,
    );

    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &500);

    s.client.cancel_campaign(&s.creator, &id);
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);

    let (has_key, stored_due_dates) = s.env.as_contract(&s.client.address, || {
        (
            s.env
                .storage()
                .persistent()
                .has(&DataKey::MilestoneDueDates(id)),
            storage::milestone_due_dates(&s.env, id, deadline),
        )
    });
    assert!(!has_key);
    assert!(stored_due_dates.is_none());
    assert!(s.client.milestone_due_dates(&id).is_empty());

    // Donor refunds remain unaffected after due-date cleanup.
    assert_eq!(s.client.refund(&donor, &id), 500);
}

#[test]
fn vote_cancel_removes_milestone_due_dates_storage() {
    use crate::{STALL_PERIOD, types::DataKey};

    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let deadline = now + 30 * DAY;
    let due_dates = vec![&s.env, now + 20 * DAY, now + 25 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://vote-cancel-due-cleanup"),
        &deadline,
        &milestones,
        &due_dates,
    );

    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &600);
    s.env.ledger().set_timestamp(now + STALL_PERIOD);

    assert!(s.client.vote_cancel(&donor, &id));
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);

    let has_key = s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .has(&DataKey::MilestoneDueDates(id))
    });
    assert!(!has_key);
}

#[test]
fn get_milestone_due_date_returns_due_date_or_none() {
    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let d0 = now + 1_000;
    let d1 = now + 2_000;
    let due_dates = vec![&s.env, d0, d1];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://due-date-single-view"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );

    assert_eq!(s.client.get_milestone_due_date(&id, &0), Some(d0));
    assert_eq!(s.client.get_milestone_due_date(&id, &1), Some(d1));
    assert_eq!(s.client.get_milestone_due_date(&id, &99), None);

    // Standard campaign without per-milestone due dates returns None.
    let standard_id = s.campaign();
    assert_eq!(s.client.get_milestone_due_date(&standard_id, &0), None);

    // Unknown campaign returns None.
    assert_eq!(s.client.get_milestone_due_date(&999_999, &0), None);
}

#[test]
fn is_milestone_overdue_returns_not_found_for_invalid_id() {
    let s = Setup::new();
    assert_eq!(
        s.client.try_is_milestone_overdue(&999),
        Err(Ok(Error::CampaignNotFound))
    );
}

#[test]
fn is_milestone_overdue_returns_false_without_due_dates() {
    let s = Setup::new();
    let id = s.campaign();
    assert!(!s.client.is_milestone_overdue(&id));

    s.pass_deadline();
    assert!(!s.client.is_milestone_overdue(&id));
}

#[test]
fn is_milestone_overdue_tracks_due_date_timestamps_and_progression() {
    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let due_dates = vec![&s.env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://overdue-view"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );

    // Before and exactly at milestone 0 due date: not overdue.
    assert!(!s.client.is_milestone_overdue(&id));
    s.env.ledger().set_timestamp(now + 10 * DAY);
    assert!(!s.client.is_milestone_overdue(&id));

    // Strictly past milestone 0 due date while still unapproved: overdue.
    s.env.ledger().set_timestamp(now + 10 * DAY + 1);
    assert!(s.client.is_milestone_overdue(&id));

    // On a fresh campaign, approving milestone 0 on time advances monitoring to milestone 1.
    let id2 = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://overdue-view-2"),
        &(now + 40 * DAY),
        &milestones,
        &vec![&s.env, now + 15 * DAY, now + 25 * DAY],
    );

    let donor = s.donor(1_000);
    s.client.donate(&donor, &id2, &1_000);
    s.client.approve_milestone(&id2, &s.proof());
    assert!(!s.client.is_milestone_overdue(&id2));

    // Advance past milestone 1 due date: overdue becomes true.
    s.env.ledger().set_timestamp(now + 25 * DAY + 1);
    assert!(s.client.is_milestone_overdue(&id2));

    // Once cancelled, the campaign is no longer active so overdue returns false.
    s.client.cancel_campaign(&s.creator, &id2);
    assert!(!s.client.is_milestone_overdue(&id2));
}

#[test]
fn create_campaign_with_due_dates_validates_by_reference_and_meters_cleanly() {
    let s = Setup::new();
    let env = &s.env;
    let now = env.ledger().timestamp();

    let milestones = vec![env, 100, 200, 300, 400];
    let due_dates = vec![
        env,
        now + 5 * DAY,
        now + 10 * DAY,
        now + 15 * DAY,
        now + 20 * DAY,
    ];

    env.cost_estimate().budget().reset_default();
    let id = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(env, "ipfs://due-dates-ref"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );
    let cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(cpu > 0);
    assert!(mem > 0);

    let campaign = s.client.get_campaign(&id);
    assert_eq!(campaign.goal, 1_000);
    assert_eq!(campaign.milestones, milestones);
    for (idx, expected_due) in due_dates.iter().enumerate() {
        assert_eq!(
            s.client.get_milestone_due_date(&id, &(idx as u32)),
            Some(expected_due)
        );
    }
}

#[test]
fn overdue_auto_cancel_attributes_cancellation_to_contract_address() {
    use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short, xdr::ContractEventBody};

    let s = Setup::new();
    let now = s.env.ledger().timestamp();
    let deadline = now + 30 * DAY;
    let due_dates = vec![&s.env, now + 5 * DAY, now + 10 * DAY];
    let milestones = vec![&s.env, 300, 700];

    let has_cancelled_event = |campaign_id: u64, expected_caller: &Address, expected_unreleased: i128| {
        let events = s.env.events().all().filter_by_contract(&s.client.address);
        events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 2 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let topic1 = Val::try_from_val(&s.env, &body.topics[1])
                .ok()
                .and_then(|v| u64::try_from_val(&s.env, &v).ok());
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| <(Address, i128)>::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("canceled"))
                && topic1 == Some(campaign_id)
                && data == Some((expected_caller.clone(), expected_unreleased))
        })
    };

    // Trigger via keeper refund_for.
    let id_for = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://overdue-cancel-for"),
        &deadline,
        &milestones,
        &due_dates,
    );
    let donor_a = s.donor(500);
    s.client.donate(&donor_a, &id_for, &500);

    // Trigger via donor refund on a second campaign.
    let id_direct = s.client.create_campaign_with_due_dates(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://overdue-cancel-direct"),
        &deadline,
        &milestones,
        &due_dates,
    );
    let donor_b = s.donor(500);
    s.client.donate(&donor_b, &id_direct, &500);

    s.env.ledger().set_timestamp(now + 6 * DAY);

    assert_eq!(s.client.refund_for(&donor_a, &id_for), 500);
    assert!(has_cancelled_event(id_for, &s.client.address, 500));
    assert!(!has_cancelled_event(id_for, &donor_a, 500));

    assert_eq!(s.client.refund(&donor_b, &id_direct), 500);
    assert!(has_cancelled_event(id_direct, &s.client.address, 500));
    assert!(!has_cancelled_event(id_direct, &donor_b, 500));
}
