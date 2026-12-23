use super::*;

// ─── refund_for tests ────────────────────────────────────────────────────────

#[test]
fn refund_for_pays_donor_never_caller() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);
    let relayer = Address::generate(&s.env);

    s.client.donate(&donor, &id, &600);
    s.client.cancel_campaign(&s.creator, &id);

    // Initial relayer balance is 0
    assert_eq!(s.token.balance(&relayer), 0);
    assert_eq!(s.token.balance(&donor), 400);

    // Relayer triggers refund on behalf of donor without donor authorization
    let auth_relayer = MockAuth {
        address: &relayer,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "refund_for",
            args: (donor.clone(), id).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    let refunded = s.client.mock_auths(&[auth_relayer]).refund_for(&donor, &id);
    assert_eq!(refunded, 600);

    // Tokens were paid to donor, NOT relayer
    assert_eq!(s.token.balance(&donor), 1000);
    assert_eq!(s.token.balance(&relayer), 0);
}

#[test]
fn refund_for_prevents_double_refund() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);

    s.client.donate(&donor, &id, &500);
    s.client.cancel_campaign(&s.creator, &id);

    // First refund succeeds
    let refunded = s.client.refund_for(&donor, &id);
    assert_eq!(refunded, 500);

    // Second refund via refund_for fails with NothingToRefund
    let second_res = s.client.try_refund_for(&donor, &id);
    assert_eq!(second_res, Err(Ok(Error::NothingToRefund)));

    // Second refund via refund fails with NothingToRefund
    let direct_refund_res = s.client.try_refund(&donor, &id);
    assert_eq!(direct_refund_res, Err(Ok(Error::NothingToRefund)));
}

#[test]
fn refund_for_matches_refund_errors_on_non_refundable_campaign() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);

    s.client.donate(&donor, &id, &300);

    // Campaign is active and on schedule: RefundNotAvailable
    let res_active = s.client.try_refund_for(&donor, &id);
    assert_eq!(res_active, Err(Ok(Error::RefundNotAvailable)));

    // Unknown campaign: CampaignNotFound
    let res_not_found = s.client.try_refund_for(&donor, &999_999);
    assert_eq!(res_not_found, Err(Ok(Error::CampaignNotFound)));

    // Cancel campaign, but test non-contributor
    s.client.cancel_campaign(&s.creator, &id);
    let non_contributor = Address::generate(&s.env);
    let res_nothing = s.client.try_refund_for(&non_contributor, &id);
    assert_eq!(res_nothing, Err(Ok(Error::NothingToRefund)));
}

#[test]
fn refund_for_requires_no_donor_auth() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1000);

    s.client.donate(&donor, &id, &400);
    s.client.cancel_campaign(&s.creator, &id);

    // Invocation with empty mock_auths (no auth whatsoever provided)
    let refunded = s.client.mock_auths(&[]).refund_for(&donor, &id);
    assert_eq!(refunded, 400);
    assert_eq!(s.token.balance(&donor), 1000);
}

#[test]
fn is_refundable_covers_all_statuses() {
    let s = Setup::new();
    let id = s.campaign();

    // 1. Active campaign within deadline is not refundable
    assert!(!s.client.is_refundable(&id));

    // 2. Cancelled campaign is refundable
    let cancel_id = s.campaign();
    s.client.cancel_campaign(&s.creator, &cancel_id);
    assert_eq!(
        s.client.get_campaign(&cancel_id).status,
        CampaignStatus::Cancelled
    );
    assert!(s.client.is_refundable(&cancel_id));

    // 3. Expired active campaign is refundable
    let expired_id = s.campaign();
    s.pass_deadline();
    assert_eq!(
        s.client.get_campaign(&expired_id).status,
        CampaignStatus::Active
    );
    assert!(s.client.is_refundable(&expired_id));

    // 4. Overdue milestone in active campaign is refundable
    let s2 = Setup::new();
    let now = s2.env.ledger().timestamp();
    let due_dates = vec![&s2.env, now + 10 * DAY, now + 20 * DAY];
    let milestones = vec![&s2.env, 300, 700];
    let overdue_id = s2.client.create_campaign_with_due_dates(
        &s2.creator,
        &s2.beneficiary,
        &s2.verifier,
        &s2.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s2.env, "ipfs://overdue"),
        &(now + 30 * DAY),
        &milestones,
        &due_dates,
    );
    assert!(!s2.client.is_refundable(&overdue_id));
    // Advance past milestone 0 due date but before campaign deadline
    s2.env.ledger().set_timestamp(now + 11 * DAY);
    assert!(s2.client.is_refundable(&overdue_id));

    // 5. Completed campaign is not refundable
    let s3 = Setup::new();
    let completed_id = s3.campaign();
    let donor = s3.donor(1000);
    s3.client.donate(&donor, &completed_id, &1000);
    s3.client.approve_milestone(&completed_id, &s3.proof()); // 300
    s3.client.approve_milestone(&completed_id, &s3.proof()); // 300
    s3.client.approve_milestone(&completed_id, &s3.proof()); // 400
    assert_eq!(
        s3.client.get_campaign(&completed_id).status,
        CampaignStatus::Completed
    );
    assert!(!s3.client.is_refundable(&completed_id));

    // 6. Non-existent campaign is not refundable
    assert!(!s3.client.is_refundable(&999_999));
}

#[test]
fn is_refundable_for_inspects_donor_eligibility_and_exact_amount() {
    let s = Setup::new();
    let id = s.campaign(); // milestones: [300, 300, 400], goal: 1000
    let donor1 = s.donor(1_000);
    let donor2 = s.donor(1_000);
    let non_donor = Address::generate(&s.env);

    // Non-existent campaign returns (false, 0)
    assert_eq!(s.client.is_refundable_for(&999_999, &donor1), (false, 0));

    // Active campaign before deadline returns (false, 0) even with contributions
    s.client.donate(&donor1, &id, &600);
    s.client.donate(&donor2, &id, &400);
    assert_eq!(s.client.is_refundable_for(&id, &donor1), (false, 0));
    assert_eq!(s.client.is_refundable_for(&id, &non_donor), (false, 0));
    assert!(s.env.auths().is_empty());

    // Release milestone 0 (300) then cancel: remaining pool is 700
    s.client.approve_milestone(&id, &s.proof());
    s.client.cancel_campaign(&s.creator, &id);

    // Cancelled campaign returns (true, exact_amount) for contributors, (false, 0) for non-donor
    // donor1: 600 * 700 / 1000 = 420, donor2: 400 * 700 / 1000 = 280
    assert_eq!(s.client.is_refundable_for(&id, &donor1), (true, 420));
    assert_eq!(s.client.is_refundable_for(&id, &donor2), (true, 280));
    assert_eq!(s.client.is_refundable_for(&id, &non_donor), (false, 0));

    // Executing refund matches estimate and clears subsequent eligibility
    let refunded = s.client.refund(&donor1, &id);
    assert_eq!(refunded, 420);
    assert_eq!(s.client.is_refundable_for(&id, &donor1), (false, 0));
    assert_eq!(s.client.is_refundable_for(&id, &donor2), (true, 280));

    // Expired campaign returns (true, exact_amount)
    let s_exp = Setup::new();
    let exp_id = s_exp.campaign();
    let exp_donor = s_exp.donor(500);
    s_exp.client.donate(&exp_donor, &exp_id, &500);
    assert_eq!(
        s_exp.client.is_refundable_for(&exp_id, &exp_donor),
        (false, 0)
    );
    s_exp.pass_deadline();
    assert_eq!(
        s_exp.client.is_refundable_for(&exp_id, &exp_donor),
        (true, 500)
    );
    assert_eq!(s_exp.client.refund(&exp_donor, &exp_id), 500);
    assert_eq!(
        s_exp.client.is_refundable_for(&exp_id, &exp_donor),
        (false, 0)
    );

    // Overdue milestone campaign includes slashed recovery in estimate
    let s_ov = Setup::new();
    let bonded = s_ov.bonded_verifier(1_000, 300);
    let now = s_ov.env.ledger().timestamp();
    let ov_id = s_ov.client.create_campaign_with_due_dates(
        &s_ov.creator,
        &s_ov.beneficiary,
        &bonded,
        &s_ov.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s_ov.env, "ipfs://overdue-donor-view"),
        &(now + 30 * DAY),
        &vec![&s_ov.env, 300, 700],
        &vec![&s_ov.env, now + 10 * DAY, now + 20 * DAY],
    );
    let ov_donor = s_ov.donor(500);
    s_ov.client.donate(&ov_donor, &ov_id, &500);
    s_ov.env.ledger().set_timestamp(now + 11 * DAY);
    s_ov.client
        .slash_verifier(&s_ov.admin, &bonded, &ov_id, &100);
    assert_eq!(
        s_ov.client.is_refundable_for(&ov_id, &ov_donor),
        (true, 600)
    );
    assert_eq!(s_ov.client.refund(&ov_donor, &ov_id), 600);
    assert_eq!(s_ov.client.is_refundable_for(&ov_id, &ov_donor), (false, 0));
}

#[test]
fn only_creator_or_admin_can_cancel() {
    let s = Setup::new();
    let id = s.campaign();
    let stranger = Address::generate(&s.env);

    assert_eq!(
        s.client.try_cancel_campaign(&stranger, &id),
        Err(Ok(Error::Unauthorized))
    );
    s.client.cancel_campaign(&s.admin, &id);
    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Cancelled);
}

#[test]
fn missing_campaign_errors() {
    let s = Setup::new();
    assert_eq!(
        s.client.try_get_campaign(&42),
        Err(Ok(Error::CampaignNotFound))
    );
}

#[test]
fn refund_removes_contribution_and_donor_keys_from_persistent_storage() {
    use crate::types::DataKey;

    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &600);
    s.client.vote_cancel(&donor, &id);

    let contrib_key = DataKey::Contribution(id, donor.clone());
    let unmatched_key = DataKey::UnmatchedDonation(id, donor.clone());
    let vote_key = DataKey::CancelVote(id, donor.clone());

    let (had_contrib, had_unmatched, had_vote) = s.env.as_contract(&s.client.address, || {
        let p = s.env.storage().persistent();
        (p.has(&contrib_key), p.has(&unmatched_key), p.has(&vote_key))
    });
    assert!(had_contrib);
    assert!(had_unmatched);
    assert!(had_vote);

    s.client.cancel_campaign(&s.creator, &id);
    assert_eq!(s.client.refund(&donor, &id), 600);
    assert_eq!(s.client.contribution_of(&id, &donor), 0);

    let (has_contrib, has_unmatched, has_vote) = s.env.as_contract(&s.client.address, || {
        let p = s.env.storage().persistent();
        (p.has(&contrib_key), p.has(&unmatched_key), p.has(&vote_key))
    });
    assert!(!has_contrib);
    assert!(!has_unmatched);
    assert!(!has_vote);

    // Querying contribution_of after removal stays 0 and does not recreate the key.
    assert_eq!(s.client.contribution_of(&id, &donor), 0);
    let recreated = s.env.as_contract(&s.client.address, || {
        s.env.storage().persistent().has(&contrib_key)
    });
    assert!(!recreated);
}

#[test]
fn refund_for_and_rollover_remove_source_contribution_storage_keys() {
    use crate::types::DataKey;

    let s = Setup::new();
    let id_a = s.campaign();
    let id_b = s.campaign();
    let donor_a = s.donor(500);
    let donor_b = s.donor(500);

    s.client.donate(&donor_a, &id_a, &400);
    s.client.donate(&donor_b, &id_a, &400);
    s.client.cancel_campaign(&s.creator, &id_a);

    assert_eq!(s.client.refund_for(&donor_a, &id_a), 400);
    assert_eq!(s.client.rollover_refund(&donor_b, &id_a, &id_b), 400);

    assert_eq!(s.client.contribution_of(&id_a, &donor_a), 0);
    assert_eq!(s.client.contribution_of(&id_a, &donor_b), 0);
    assert_eq!(s.client.contribution_of(&id_b, &donor_b), 400);

    let (has_a, has_b_src, has_b_dst) = s.env.as_contract(&s.client.address, || {
        let p = s.env.storage().persistent();
        (
            p.has(&DataKey::Contribution(id_a, donor_a.clone())),
            p.has(&DataKey::Contribution(id_a, donor_b.clone())),
            p.has(&DataKey::Contribution(id_b, donor_b.clone())),
        )
    });
    assert!(!has_a);
    assert!(!has_b_src);
    assert!(has_b_dst);
}

#[test]
fn zero_rounding_refund_skips_token_transfer_and_returns_zero() {
    let s = Setup::new();
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://zero-refund"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 990, 10],
    );
    let donor_big = s.donor(990);
    let donor_tiny = s.donor(MIN_DONATION_AMOUNT);

    s.client.donate(&donor_big, &id, &990);
    s.client.donate(&donor_tiny, &id, &MIN_DONATION_AMOUNT);
    s.client.approve_milestone(&id, &s.proof());
    s.client.cancel_campaign(&s.creator, &id);

    // Pro-rata refund: 10 * (1000 - 990) / 1000 = 0.
    let refunded = s.client.refund(&donor_tiny, &id);
    assert_eq!(refunded, 0);
    assert_eq!(s.token.balance(&donor_tiny), 0);
    assert_eq!(s.token.balance(&s.client.address), 10);

    let events = s.env.events().all();
    assert_eq!(
        events.events().len(),
        1,
        "only Refunded event should be emitted without a token transfer"
    );
}

// ─── Dust recovery tests ─────────────────────────────────────────────────────

#[test]
fn sweep_dust_requires_admin_and_rejects_self_recipient() {
    let s = Setup::new();
    let treasury = Address::generate(&s.env);

    // Non-admin invocation fails authorization.
    let res = s
        .client
        .mock_auths(&[])
        .try_sweep_dust(&s.token.address, &treasury);
    assert_eq!(res.unwrap_err(), Err(InvokeError::Abort));

    // Contract address cannot be the sweep recipient.
    assert_eq!(
        s.client.try_sweep_dust(&s.token.address, &s.client.address),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn sweep_dust_recovers_abandoned_rounding_dust_and_protects_obligations() {
    let s = Setup::new();
    let treasury = Address::generate(&s.env);

    // Campaign 0: 3 asymmetrical donors (100, 200, 400 = 700), milestone 0 (200) released.
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://dust-campaign"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 200, 500],
    );
    let donor_a = s.donor(100);
    let donor_b = s.donor(200);
    let donor_c = s.donor(400);
    s.client.donate(&donor_a, &id, &100);
    s.client.donate(&donor_b, &id, &200);
    s.client.donate(&donor_c, &id, &400);
    s.client.approve_milestone(&id, &s.proof());
    s.client.cancel_campaign(&s.creator, &id);

    // Active obligations on other campaigns, sponsor pools, and verifier bonds must stay protected.
    let active_id = s.campaign();
    let active_donor = s.donor(1_000);
    s.client.donate(&active_donor, &active_id, &800);
    let sponsor = s.donor(1_000_000);
    s.client
        .deposit_sponsor_pool(&sponsor, &active_id, &5_000, &1_000_000);
    let _bonded = s.bonded_verifier(1_000, 500);

    // When obligations equal balance, sweeping transfers 0.
    assert_eq!(s.client.sweep_dust(&s.token.address, &treasury), 0);
    assert_eq!(s.token.balance(&treasury), 0);

    // First two asymmetrical refunds: 71 and 142 (third donor still owes 285 + 2 dust).
    assert_eq!(s.client.refund(&donor_a, &id), 71);
    assert_eq!(s.client.refund(&donor_b, &id), 142);
    // Still not finalized because donor_c has not claimed yet.
    assert_eq!(s.client.sweep_dust(&s.token.address, &treasury), 0);

    // Third donor refunds 285; 500 - (71 + 142 + 285) = 2 stroops of dust remain.
    assert_eq!(s.client.refund(&donor_c, &id), 285);
    let expected_protected = 800 + 1_000_000 + 500;
    assert_eq!(s.token.balance(&s.client.address), expected_protected + 2);

    // Sweep transfers only the 2 stroops of abandoned dust and emits DustSwept.
    assert_eq!(s.client.sweep_dust(&s.token.address, &treasury), 2);
    assert!(!s.env.events().all().events().is_empty());
    assert_eq!(s.token.balance(&treasury), 2);
    assert_eq!(s.token.balance(&s.client.address), expected_protected);

    // Repeated sweep finds 0 surplus.
    assert_eq!(s.client.sweep_dust(&s.token.address, &treasury), 0);
}

#[test]
fn refunded_event_supports_donor_topic_wildcard_lookup() {
    use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short, xdr::ContractEventBody};

    let s = Setup::new();
    let id1 = s.campaign();
    let id2 = s.campaign();

    let donor_a = s.donor(1_000);
    let donor_b = s.donor(1_000);
    s.client.donate(&donor_a, &id1, &200);
    s.client.donate(&donor_b, &id1, &400);
    s.client.donate(&donor_a, &id2, &350);

    s.client.cancel_campaign(&s.creator, &id1);
    s.client.cancel_campaign(&s.creator, &id2);

    assert_eq!(s.client.refund(&donor_a, &id1), 200);
    assert_eq!(s.client.refund(&donor_b, &id1), 400);
    assert_eq!(s.client.refund(&donor_a, &id2), 350);

    let find_donor_refunds = |target_donor: &Address| -> std::vec::Vec<(u64, i128)> {
        s.env
            .events()
            .all()
            .filter_by_contract(&s.client.address)
            .events()
            .iter()
            .filter_map(|ev| {
                let ContractEventBody::V0(body) = &ev.body;
                if body.topics.len() != 3 {
                    return None;
                }
                if Symbol::try_from_val(&s.env, &body.topics[0]) != Ok(symbol_short!("refunded")) {
                    return None;
                }
                let topic2_val = Val::try_from_val(&s.env, &body.topics[2]).ok()?;
                let donor = Address::try_from_val(&s.env, &topic2_val).ok()?;
                if &donor != target_donor {
                    return None;
                }
                let topic1_val = Val::try_from_val(&s.env, &body.topics[1]).ok()?;
                let campaign_id = u64::try_from_val(&s.env, &topic1_val).ok()?;
                let data_val = Val::try_from_val(&s.env, &body.data).ok()?;
                let amount = i128::try_from_val(&s.env, &data_val).ok()?;
                Some((campaign_id, amount))
            })
            .collect()
    };

    assert_eq!(
        find_donor_refunds(&donor_a).as_slice(),
        &[(id1, 200), (id2, 350)]
    );
    assert_eq!(find_donor_refunds(&donor_b).as_slice(), &[(id1, 400)]);
}
