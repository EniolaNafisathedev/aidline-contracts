use super::*;

// ─── Pledges (issue #30) ──────────────────────────────────────────────────────

#[test]
fn pledge_amount_must_be_positive() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &0),
        Err(Ok(Error::InvalidPledge))
    );
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &-5),
        Err(Ok(Error::InvalidPledge))
    );
}

#[test]
fn pledge_needs_enough_allowance() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &300),
        Err(Ok(Error::InvalidPledge))
    );

    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &299, &expiry);
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &300),
        Err(Ok(Error::InvalidPledge))
    );
}

#[test]
fn pledge_rejects_expired_allowance_and_accepts_future_allowance() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);

    // Approve an allowance that expires shortly, then advance past its expiration ledger.
    let short_expiry = s.env.ledger().sequence() + 5;
    s.token
        .approve(&donor, &s.client.address, &300, &short_expiry);
    s.env.ledger().set_sequence_number(short_expiry + 1);
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &300),
        Err(Ok(Error::InvalidPledge))
    );

    // Re-approve with a future expiration ledger covering the campaign deadline (30 days at ~5s/ledger).
    let future_expiry = s.env.ledger().sequence() + 30 * 17_280 + 1_000;
    s.token
        .approve(&donor, &s.client.address, &300, &future_expiry);
    let pledge_id = s.client.create_pledge(&donor, &id, &300);
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pledged_amount, 300);
}

#[test]
fn pledge_rejects_amount_exceeding_campaign_goal_and_accepts_goal() {
    let s = Setup::new();
    let id = s.campaign(); // Goal 1_000
    let donor = s.donor(2_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &1_001, &expiry);

    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &1_001),
        Err(Ok(Error::InvalidPledge))
    );

    let pledge_id = s.client.create_pledge(&donor, &id, &1_000);
    assert_eq!(
        s.client.get_pledge(&pledge_id).unwrap().pledged_amount,
        1_000
    );
}

#[test]
fn pledge_needs_an_open_campaign() {
    let s = Setup::new();
    let donor = s.donor(1_000);
    assert_eq!(
        s.client.try_create_pledge(&donor, &7, &100),
        Err(Ok(Error::CampaignNotFound))
    );
    let id = s.campaign();
    s.pass_deadline();
    assert_eq!(
        s.client.try_create_pledge(&donor, &id, &100),
        Err(Ok(Error::CampaignExpired))
    );
}

#[test]
fn a_pledge_moves_no_money_until_a_milestone_is_approved() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &300, &expiry);

    let pledge_id = s.client.create_pledge(&donor, &id, &300);
    assert_eq!(s.token.balance(&donor), 1_000);
    assert_eq!(s.client.get_campaign(&id).raised, 0);
    let pledge = s.client.get_pledge(&pledge_id).unwrap();
    assert_eq!(pledge.pledged_amount, 300);
    assert_eq!(pledge.pulled_amount, 0);
    assert!(pledge.active);

    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.token.balance(&donor), 700);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 300);
}

#[test]
fn pledgor_with_an_empty_wallet_does_not_block_milestone_approval() {
    let s = Setup::new();
    let id = s.campaign();
    let pledger = s.donor(300);
    let donor = s.donor(300);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledger, &s.client.address, &500, &expiry);
    let pledge_id = s.client.create_pledge(&pledger, &id, &300);

    // The pledgor moves their tokens away after pledging.
    s.token.transfer(&pledger, &donor, &300);
    assert_eq!(s.token.balance(&pledger), 0);

    s.client.donate(&donor, &id, &300);
    s.client.approve_milestone(&id, &s.proof());
    assert!(!s.env.events().all().events().is_empty(), "PledgeSkipped");

    assert_eq!(s.token.balance(&s.beneficiary), 300);
    let pledge = s.client.get_pledge(&pledge_id).unwrap();
    assert_eq!(pledge.pulled_amount, 0);
    assert!(pledge.active);
}

#[test]
fn pledge_pull_is_limited_to_the_wallet_balance() {
    let s = Setup::new();
    let id = s.campaign();
    let pledger = s.donor(300);
    let donor = s.donor(500);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledger, &s.client.address, &300, &expiry);
    let pledge_id = s.client.create_pledge(&pledger, &id, &300);

    s.token.transfer(&pledger, &donor, &200);
    s.client.donate(&donor, &id, &200);
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.token.balance(&pledger), 0);
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 100);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
}

#[test]
fn pledge_pulls_never_push_raised_past_the_goal() {
    let s = Setup::new();
    let id = s.campaign(); // Goal 1000
    let pledger = s.donor(1_000);
    let donor = s.donor(900);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledger, &s.client.address, &300, &expiry);
    let pledge_id = s.client.create_pledge(&pledger, &id, &300);

    s.client.donate(&donor, &id, &900);
    // Milestones 0 and 1 (300 each) are already covered by direct escrow, so 0 is pulled.
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 0);
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 0);

    // Milestone 2 (400) has 300 in escrow, so only the 100 unfunded delta is pulled.
    s.client.approve_milestone(&id, &s.proof());

    let campaign = s.client.get_campaign(&id);
    assert_eq!(campaign.raised, 1_000);
    assert!(campaign.raised <= campaign.goal);
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 100);
    assert_eq!(s.token.balance(&pledger), 900);
}

#[test]
fn pledge_pulls_zero_when_escrow_already_covers_milestone() {
    let s = Setup::new();
    let id = s.campaign(); // Milestone 0 = 300
    let pledger = s.donor(1_000);
    let donor = s.donor(300);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledger, &s.client.address, &300, &expiry);
    let pledge_id = s.client.create_pledge(&pledger, &id, &300);

    s.client.donate(&donor, &id, &300);
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.get_campaign(&id).raised, 300);
    assert_eq!(s.client.get_pledge(&pledge_id).unwrap().pulled_amount, 0);
    assert_eq!(s.token.balance(&pledger), 1_000);
}

#[test]
fn pledge_pulls_only_unfunded_milestone_delta() {
    let s = Setup::new();
    let id = s.campaign(); // Milestones: [300, 300, 400]
    let pledger_a = s.donor(1_000);
    let pledger_b = s.donor(1_000);
    let donor = s.donor(300);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token
        .approve(&pledger_a, &s.client.address, &300, &expiry);
    s.token
        .approve(&pledger_b, &s.client.address, &300, &expiry);
    let pid_a = s.client.create_pledge(&pledger_a, &id, &300);
    let pid_b = s.client.create_pledge(&pledger_b, &id, &300);

    // Milestone 0 (300) with 200 in escrow: pulls only 100 total (50 each).
    s.client.donate(&donor, &id, &200);
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.get_campaign(&id).raised, 300);
    assert_eq!(s.client.get_pledge(&pid_a).unwrap().pulled_amount, 50);
    assert_eq!(s.client.get_pledge(&pid_b).unwrap().pulled_amount, 50);

    // Milestone 1 (300) with 100 in escrow: pulls only 200 total (100 each).
    s.client.donate(&donor, &id, &100);
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.token.balance(&s.beneficiary), 600);
    assert_eq!(s.client.get_campaign(&id).raised, 600);
    assert_eq!(s.client.get_pledge(&pid_a).unwrap().pulled_amount, 150);
    assert_eq!(s.client.get_pledge(&pid_b).unwrap().pulled_amount, 150);
}

#[test]
fn donor_can_cancel_pledge() {
    use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short};

    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &300, &expiry);

    let pledge_id = s.client.create_pledge(&donor, &id, &300);
    assert!(s.client.get_pledge(&pledge_id).unwrap().active);

    s.client.cancel_pledge(&donor, &pledge_id);

    let events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        events.events().iter().any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 3 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let topic1 = Val::try_from_val(&s.env, &body.topics[1])
                .ok()
                .and_then(|v| u64::try_from_val(&s.env, &v).ok());
            let topic2 = Address::try_from_val(&s.env, &body.topics[2]);
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| u64::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("pl_canc"))
                && topic1 == Some(id)
                && topic2 == Ok(donor.clone())
                && data == Some(pledge_id)
        }),
        "expected PledgeCancelled event with pledge_id, campaign_id, and donor"
    );

    let pledge = s.client.get_pledge(&pledge_id).unwrap();
    assert!(!pledge.active);
}

#[test]
fn cancelled_pledge_is_never_pulled() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    let other_donor = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &300, &expiry);

    let pledge_id = s.client.create_pledge(&donor, &id, &300);
    s.client.cancel_pledge(&donor, &pledge_id);

    // Direct donation covers milestone 0 (300)
    s.client.donate(&other_donor, &id, &300);

    // Milestone approval pulls from active pledges and escrow
    s.client.approve_milestone(&id, &s.proof());

    // Donor balance was NOT pulled
    assert_eq!(s.token.balance(&donor), 1_000);
    let pledge = s.client.get_pledge(&pledge_id).unwrap();
    assert_eq!(pledge.pulled_amount, 0);
    assert!(!pledge.active);
}

#[test]
fn cancelling_pledge_twice_fails() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &300, &expiry);

    let pledge_id = s.client.create_pledge(&donor, &id, &300);
    s.client.cancel_pledge(&donor, &pledge_id);

    let res = s.client.try_cancel_pledge(&donor, &pledge_id);
    assert_eq!(res, Err(Ok(Error::PledgeAlreadyCancelled)));
}

#[test]
fn only_pledge_donor_can_cancel() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    let stranger = Address::generate(&s.env);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&donor, &s.client.address, &300, &expiry);

    let pledge_id = s.client.create_pledge(&donor, &id, &300);

    // Stranger calls with stranger's auth
    let auth = MockAuth {
        address: &stranger,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "cancel_pledge",
            args: (stranger.clone(), pledge_id).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    let res = s
        .client
        .mock_auths(&[auth])
        .try_cancel_pledge(&stranger, &pledge_id);
    assert_eq!(res, Err(Ok(Error::Unauthorized)));

    // Stranger pretending to pass donor address without donor's auth
    let auth_fake = MockAuth {
        address: &stranger,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "cancel_pledge",
            args: (donor.clone(), pledge_id).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    let res_fake = s
        .client
        .mock_auths(&[auth_fake])
        .try_cancel_pledge(&donor, &pledge_id);
    assert_eq!(res_fake.unwrap_err(), Err(InvokeError::Abort));

    // Pledge remains active
    assert!(s.client.get_pledge(&pledge_id).unwrap().active);
}

#[test]
fn cancel_nonexistent_pledge_fails() {
    let s = Setup::new();
    let donor = Address::generate(&s.env);
    let res = s.client.try_cancel_pledge(&donor, &999_999);
    assert_eq!(res, Err(Ok(Error::InvalidPledge)));
}

#[test]
fn extend_campaign_ttl_allows_entry_to_survive_past_original_ttl() {
    let s = Setup::new();
    let id = s.campaign();

    // Verify initial campaign exists
    let initial = s.client.get_campaign(&id);
    assert_eq!(initial.id, id);

    // 120 days in ledgers = 120 * 17_280 = 2_073_600
    let day_in_ledgers = 17_280;

    // Advance sequence number to day 100
    s.env.ledger().set_sequence_number(100 * day_in_ledgers);

    // Extend TTL publicly without any auth
    s.client.extend_campaign_ttl(&id);

    // Advance past the original 120-day persistent lifetime (to day 150)
    s.env.ledger().set_sequence_number(150 * day_in_ledgers);

    // The campaign entry survives because its TTL was extended
    let campaign = s.client.get_campaign(&id);
    assert_eq!(campaign.id, id);
    assert_eq!(campaign.goal, 1000);
}

#[test]
fn extend_campaign_ttl_validates_existence_and_requires_no_auth() {
    let s = Setup::new();
    let id = s.campaign();

    // Non-existent campaign returns CampaignNotFound
    assert_eq!(
        s.client.try_extend_campaign_ttl(&9999),
        Err(Ok(Error::CampaignNotFound))
    );

    // Any caller can extend TTL without specific authorization
    assert_eq!(s.client.try_extend_campaign_ttl(&id), Ok(Ok(())));
}

#[test]
fn pledge_pull_overflow_skips_pledge_safely() {
    let s = Setup::new();
    let milestone_val = i128::MAX / 10;
    let milestones = vec![&s.env, milestone_val];
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://overflow-pledge"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &milestones,
    );

    let donor_overflow = s.donor(milestone_val);
    let donor_normal = s.donor(1_000);
    let donor_direct = s.donor(milestone_val);
    let expiry = s.env.ledger().sequence() + 1_000;

    let pledge_large = milestone_val;
    s.token
        .approve(&donor_overflow, &s.client.address, &pledge_large, &expiry);
    s.token
        .approve(&donor_normal, &s.client.address, &5, &expiry);

    let pid_overflow = s.client.create_pledge(&donor_overflow, &id, &pledge_large);
    let pid_normal = s.client.create_pledge(&donor_normal, &id, &5);

    // Partial direct donation leaves 100 needed so pull_pledges runs and hits
    // needed * pledge_large overflow on i128::MAX.
    s.client.donate(&donor_direct, &id, &(milestone_val - 100));

    // Initial balances
    assert_eq!(s.token.balance(&donor_overflow), pledge_large);
    assert_eq!(s.token.balance(&donor_normal), 1_000);

    // Approve milestone: 100 * pledge_large overflows i128::MAX.
    // Instead of panicking or draining donor_overflow, pull_pledges skips
    // donor_overflow safely and approval fails cleanly with MilestoneNotFunded.
    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::MilestoneNotFunded))
    );

    // donor_overflow was safely skipped - balance untouched and pulled_amount is 0
    assert_eq!(s.token.balance(&donor_overflow), pledge_large);
    assert_eq!(s.client.get_pledge(&pid_overflow).unwrap().pulled_amount, 0);

    // donor_normal balance and pledge are untouched
    let pledge_normal = s.client.get_pledge(&pid_normal).unwrap();
    assert_eq!(pledge_normal.pulled_amount, 0);
    assert_eq!(s.token.balance(&donor_normal), 1_000);
}

#[test]
fn get_active_pledges_for_campaign_filters_cancelled_and_exhausted_pledges() {
    let s = Setup::new();
    let id1 = s.campaign(); // milestones: [300, 300, 400]
    let id2 = s.campaign();

    // Empty vector when campaign has no pledges or does not exist
    assert_eq!(s.client.get_active_pledges_for_campaign(&id1).len(), 0);
    assert_eq!(s.client.get_active_pledges_for_campaign(&999_999).len(), 0);

    let p1 = s.donor(1_000);
    let p2 = s.donor(1_000);
    let p3 = s.donor(1_000);
    let p_other = s.donor(1_000);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&p1, &s.client.address, &300, &expiry);
    s.token.approve(&p2, &s.client.address, &100, &expiry);
    s.token.approve(&p3, &s.client.address, &200, &expiry);
    s.token.approve(&p_other, &s.client.address, &250, &expiry);

    let pid1 = s.client.create_pledge(&p1, &id1, &300);
    let pid2 = s.client.create_pledge(&p2, &id1, &100);
    let pid3 = s.client.create_pledge(&p3, &id1, &200);
    let pid_other = s.client.create_pledge(&p_other, &id2, &250);

    // 3 pledges returned for id1, isolated from id2, requires no auth
    let active_initial = s.client.get_active_pledges_for_campaign(&id1);
    assert!(s.env.auths().is_empty());
    assert_eq!(active_initial.len(), 3);
    assert_eq!(active_initial.get(0).unwrap().pledge_id, pid1);
    assert_eq!(active_initial.get(1).unwrap().pledge_id, pid2);
    assert_eq!(active_initial.get(2).unwrap().pledge_id, pid3);

    let active_id2 = s.client.get_active_pledges_for_campaign(&id2);
    assert_eq!(active_id2.len(), 1);
    assert_eq!(active_id2.get(0).unwrap().pledge_id, pid_other);

    // Cancelling pid3 excludes it from active pledges
    s.client.cancel_pledge(&p3, &pid3);
    let after_cancel = s.client.get_active_pledges_for_campaign(&id1);
    assert_eq!(after_cancel.len(), 2);
    assert_eq!(after_cancel.get(0).unwrap().pledge_id, pid1);
    assert_eq!(after_cancel.get(1).unwrap().pledge_id, pid2);

    // Approving milestone 0 (300) with 0 escrow pulls proportionally from pid1 (300) and pid2 (100):
    // pid1 share = 300 * 300 / 400 = 225 (75 remaining -> still active),
    // pid2 share = 300 * 100 / 400 = 75 (25 remaining -> still active).
    s.client.approve_milestone(&id1, &s.proof());
    let after_partial = s.client.get_active_pledges_for_campaign(&id1);
    assert_eq!(after_partial.len(), 2);
    assert_eq!(after_partial.get(0).unwrap().pulled_amount, 225);
    assert_eq!(after_partial.get(1).unwrap().pulled_amount, 75);

    // Approving milestone 1 (300) with 0 escrow pulls remaining 75 from pid1 and 25 from pid2:
    // need 200 direct escrow + 100 from pledges so both pledges are exhausted cleanly.
    let direct = s.donor(200);
    s.client.donate(&direct, &id1, &200);
    s.client.approve_milestone(&id1, &s.proof());

    // Exhausted pledges are excluded
    assert_eq!(s.client.get_active_pledges_for_campaign(&id1).len(), 0);
}

#[test]
fn test_pull_pledges_across_ten_pledges() {
    let s = Setup::new();
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://ten-pledges"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 1_000],
    );

    let expiry = s.env.ledger().sequence() + 1_000;
    let mut pledge_ids = soroban_sdk::Vec::new(&s.env);
    for _ in 0..10 {
        let pledger = s.donor(100);
        s.token.approve(&pledger, &s.client.address, &100, &expiry);
        let pid = s.client.create_pledge(&pledger, &id, &100);
        pledge_ids.push_back(pid);
    }

    assert_eq!(s.client.approve_milestone(&id, &s.proof()), 1_000);
    assert_eq!(s.token.balance(&s.beneficiary), 1_000);

    let campaign = s.client.get_campaign(&id);
    assert_eq!(campaign.raised, 1_000);
    assert_eq!(campaign.released, 1_000);
    assert_eq!(campaign.status, CampaignStatus::Completed);
    assert_eq!(s.client.get_active_pledges_for_campaign(&id).len(), 0);
    for pid in pledge_ids.iter() {
        let p = s.client.get_pledge(&pid).unwrap();
        assert_eq!(p.pulled_amount, 100);
        assert!(!p.active);
    }
}

#[test]
fn multi_pledge_pull_settles_proportionally_with_id_iteration() {
    let s = Setup::new();
    let id = s.campaign(); // milestones: [300, 300, 400]
    let expiry = s.env.ledger().sequence() + 1_000;

    let d1 = s.donor(500);
    let d2 = s.donor(500);
    let d3 = s.donor(500);
    let d_cancelled = s.donor(500);

    s.token.approve(&d1, &s.client.address, &300, &expiry);
    s.token.approve(&d2, &s.client.address, &200, &expiry);
    s.token.approve(&d3, &s.client.address, &100, &expiry);
    s.token
        .approve(&d_cancelled, &s.client.address, &400, &expiry);

    let pid1 = s.client.create_pledge(&d1, &id, &300);
    let pid2 = s.client.create_pledge(&d2, &id, &200);
    let pid3 = s.client.create_pledge(&d3, &id, &100);
    let pid_c = s.client.create_pledge(&d_cancelled, &id, &400);
    s.client.cancel_pledge(&d_cancelled, &pid_c);

    // Milestone 0 needs 300 from total_remaining = 600 (300 + 200 + 100):
    // shares are 150, 100, 50 respectively.
    s.env.cost_estimate().budget().reset_default();
    s.client.approve_milestone(&id, &s.proof());
    let cpu = s.env.cost_estimate().budget().cpu_instruction_cost();
    let mem = s.env.cost_estimate().budget().memory_bytes_cost();
    assert!(cpu > 0);
    assert!(mem > 0);

    assert_eq!(s.client.get_pledge(&pid1).unwrap().pulled_amount, 150);
    assert_eq!(s.client.get_pledge(&pid2).unwrap().pulled_amount, 100);
    assert_eq!(s.client.get_pledge(&pid3).unwrap().pulled_amount, 50);
    assert_eq!(s.client.get_pledge(&pid_c).unwrap().pulled_amount, 0);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(s.client.get_campaign(&id).raised, 300);
}

#[test]
fn cancel_pledge_prunes_id_from_campaign_pledges() {
    let s = Setup::new();
    let id = s.campaign();
    let expiry = s.env.ledger().sequence() + 1_000;

    let d0 = s.donor(500);
    let d1 = s.donor(500);
    let d2 = s.donor(500);
    s.token.approve(&d0, &s.client.address, &100, &expiry);
    s.token.approve(&d1, &s.client.address, &100, &expiry);
    s.token.approve(&d2, &s.client.address, &100, &expiry);

    let pid0 = s.client.create_pledge(&d0, &id, &100);
    let pid1 = s.client.create_pledge(&d1, &id, &100);
    let pid2 = s.client.create_pledge(&d2, &id, &100);

    s.client.cancel_pledge(&d1, &pid1);

    let stored_ids: soroban_sdk::Vec<u64> = s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .persistent()
            .get(&crate::types::DataKey::CampaignPledges(id))
            .unwrap()
    });
    assert_eq!(stored_ids.len(), 2);
    assert_eq!(stored_ids.get(0), Some(pid0));
    assert_eq!(stored_ids.get(1), Some(pid2));

    let active = s.client.get_active_pledges_for_campaign(&id);
    assert_eq!(active.len(), 2);
    assert_eq!(active.get(0).unwrap().id, pid0);
    assert_eq!(active.get(1).unwrap().id, pid2);
}
