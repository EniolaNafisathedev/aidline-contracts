// ─── Issue #117: streaming release ───────────────────────────────────────────

use super::*;

/// Milestones 300, 300, 400 where only the first streams, over 10 days.
fn streamed(s: &Setup) -> u64 {
    s.client.create_campaign_with_streams(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://stream"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 300, 300, 400],
        &vec![&s.env, 10, 0, 0],
    )
}

fn jump(s: &Setup, seconds: u64) {
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + seconds);
}

#[test]
fn vested_amount_follows_time_and_can_be_claimed_repeatedly() {
    let s = Setup::new();
    let id = streamed(&s);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    s.client.approve_milestone(&id, &s.proof());
    // Nothing moves at approval.
    assert_eq!(s.token.balance(&s.beneficiary), 0);
    assert_eq!(
        s.client.try_claim_streamed(&id),
        Err(Ok(Error::NothingToClaim))
    );

    jump(&s, 5 * DAY);
    assert_eq!(s.client.claim_streamed(&id), 150);
    assert_eq!(s.token.balance(&s.beneficiary), 150);

    // A quarter of the remaining half: 2.5 days is 75.
    jump(&s, DAY * 5 / 2);
    assert_eq!(s.client.claim_streamed(&id), 75);

    // Long after the end the total is capped at the milestone.
    jump(&s, 100 * DAY);
    assert_eq!(s.client.claim_streamed(&id), 75);
    assert_eq!(s.token.balance(&s.beneficiary), 300);
    assert_eq!(
        s.client.try_claim_streamed(&id),
        Err(Ok(Error::NothingToClaim))
    );
}

#[test]
fn lump_sum_milestones_still_pay_immediately() {
    let s = Setup::new();
    let id = streamed(&s);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);
    s.client.approve_milestone(&id, &s.proof());

    // Milestone 1 has no stream days.
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.token.balance(&s.beneficiary), 300);
}

#[test]
fn cancel_keeps_the_vested_part_and_refunds_the_unvested_part() {
    let s = Setup::new();
    let id = streamed(&s);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);
    s.client.approve_milestone(&id, &s.proof());

    // 3 of 10 days: 90 of 300 has vested.
    jump(&s, 3 * DAY);
    s.client.cancel_campaign(&s.creator, &id);

    // Released shrinks from 300 to the vested 90, so 910 is refundable.
    assert_eq!(s.client.get_campaign(&id).released, 90);
    assert_eq!(s.client.refund(&donor, &id), 910);

    // The beneficiary can still claim what had vested, but nothing more,
    // however long they wait.
    jump(&s, 30 * DAY);
    assert_eq!(s.client.claim_streamed(&id), 90);
    assert_eq!(s.token.balance(&s.beneficiary), 90);
    assert_eq!(s.token.balance(&s.client.address), 0);
}

#[test]
fn an_expired_campaign_settles_its_streams_on_the_first_refund() {
    let s = Setup::new();
    let id = streamed(&s);
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);
    s.client.approve_milestone(&id, &s.proof());

    jump(&s, 2 * DAY);
    s.pass_deadline();
    // Vested at the deadline check: 31 days is more than the stream, so all
    // 300 has vested and the refund pool is the other 700.
    assert_eq!(s.client.refund(&donor, &id), 700);
    assert_eq!(s.client.claim_streamed(&id), 300);
}

#[test]
fn stream_days_must_match_the_milestones() {
    let s = Setup::new();
    assert_eq!(
        s.client.try_create_campaign_with_streams(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &String::from_str(&s.env, "ipfs://bad"),
            &(s.env.ledger().timestamp() + 30 * DAY),
            &vec![&s.env, 300, 300, 400],
            &vec![&s.env, 10],
        ),
        Err(Ok(Error::InvalidStream))
    );
}

#[test]
fn any_split_beneficiary_can_trigger_claim_streamed_for_and_outsiders_are_rejected() {
    let s = Setup::new();
    let (a, b, outsider) = (
        Address::generate(&s.env),
        Address::generate(&s.env),
        Address::generate(&s.env),
    );
    let mut beneficiaries = vec![&s.env];
    beneficiaries.push_back(crate::Beneficiary {
        to: a.clone(),
        bps: 6_000,
    });
    beneficiaries.push_back(crate::Beneficiary {
        to: b.clone(),
        bps: 4_000,
    });
    let id = s.client.create_campaign_beneficiaries(
        &s.creator,
        &beneficiaries,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://split-stream"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 1_000],
    );
    s.env.as_contract(&s.client.address, || {
        crate::storage::set_milestone_stream_days(&s.env, id, &vec![&s.env, 10]);
    });

    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);
    s.client.approve_milestone(&id, &s.proof());

    jump(&s, 5 * DAY);

    // Non-beneficiary caller is rejected with Unauthorized.
    assert_eq!(
        s.client.try_claim_streamed_for(&outsider, &id),
        Err(Ok(Error::Unauthorized))
    );

    // Secondary beneficiary triggers claim_streamed_for; both receive their bps share.
    assert_eq!(s.client.claim_streamed_for(&b, &id), 500);
    assert_eq!(s.token.balance(&a), 300);
    assert_eq!(s.token.balance(&b), 200);
}

#[test]
fn repeated_micro_claims_do_not_skew_split_payout_dust_to_beneficiary_zero() {
    let s = Setup::new();
    let (a, b) = (Address::generate(&s.env), Address::generate(&s.env));
    let mut beneficiaries = vec![&s.env];
    beneficiaries.push_back(crate::Beneficiary {
        to: a.clone(),
        bps: 5_000,
    });
    beneficiaries.push_back(crate::Beneficiary {
        to: b.clone(),
        bps: 5_000,
    });

    // 10_000 tokens streamed over 10 days; claim 10 times.
    let id = s.client.create_campaign_beneficiaries(
        &s.creator,
        &beneficiaries,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://split-micro"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 10_000],
    );
    s.env.as_contract(&s.client.address, || {
        crate::storage::set_milestone_stream_days(&s.env, id, &vec![&s.env, 10]);
    });
    let donor = s.donor(10_000);
    s.client.donate(&donor, &id, &10_000);
    s.client.approve_milestone(&id, &s.proof());

    for _ in 0..10 {
        jump(&s, DAY);
        s.client.claim_streamed_for(&a, &id);
    }
    assert_eq!(s.token.balance(&a), 5_000);
    assert_eq!(s.token.balance(&b), 5_000);

    // 1-stroop micro-claims: 10 claims of 1 stroop each over a 10-token stream
    // must still split 5/5 rather than sending all 10 stroops of dust to a.
    let (c, d) = (Address::generate(&s.env), Address::generate(&s.env));
    let mut micro_beneficiaries = vec![&s.env];
    micro_beneficiaries.push_back(crate::Beneficiary {
        to: c.clone(),
        bps: 5_000,
    });
    micro_beneficiaries.push_back(crate::Beneficiary {
        to: d.clone(),
        bps: 5_000,
    });
    let micro_id = s.client.create_campaign_beneficiaries(
        &s.creator,
        &micro_beneficiaries,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://split-1-stroop"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 10],
    );
    s.env.as_contract(&s.client.address, || {
        crate::storage::set_milestone_stream_days(&s.env, micro_id, &vec![&s.env, 1]);
    });
    let micro_donor = s.donor(10);
    s.client.donate(&micro_donor, &micro_id, &10);
    s.client.approve_milestone(&micro_id, &s.proof());

    let step = DAY / 10;
    for _ in 0..10 {
        jump(&s, step);
        assert_eq!(s.client.claim_streamed_for(&c, &micro_id), 1);
    }
    assert_eq!(s.token.balance(&c), 5);
    assert_eq!(s.token.balance(&d), 5);
}
