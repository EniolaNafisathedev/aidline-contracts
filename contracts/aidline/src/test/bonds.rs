use super::*;

// ─── Verifier bonds (issue #29) ───────────────────────────────────────────────

#[test]
fn bond_below_requirement_is_rejected() {
    let s = Setup::new();
    s.client.set_bond_requirement(&500);
    let v = s.donor(1_000);
    assert_eq!(
        s.client.try_register_with_bond(&v, &499),
        Err(Ok(Error::BondRequired))
    );
    assert!(!s.client.is_verifier(&v));
    assert_eq!(s.token.balance(&v), 1_000);
}

#[test]
fn zero_bond_is_rejected_even_when_no_bond_is_required() {
    let s = Setup::new();
    let v = s.donor(1_000);
    assert_eq!(
        s.client.try_register_with_bond(&v, &0),
        Err(Ok(Error::BondRequired))
    );
}

#[test]
fn negative_bond_requirement_is_rejected() {
    let s = Setup::new();
    assert_eq!(
        s.client.try_set_bond_requirement(&-1),
        Err(Ok(Error::InvalidAmount))
    );
}

#[test]
fn posting_a_bond_registers_the_verifier_and_escrows_the_tokens() {
    let s = Setup::new();
    s.client.set_bond_requirement(&500);
    let v = s.bonded_verifier(1_000, 600);

    assert!(s.client.is_verifier(&v));
    assert_eq!(s.token.balance(&v), 400);
    assert_eq!(s.token.balance(&s.client.address), 600);

    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.amount, 600);
    assert_eq!(bond.remaining, 600);
    assert_eq!(bond.status, BondStatus::Active);
}

#[test]
fn an_already_registered_verifier_cannot_post_a_bond() {
    let s = Setup::new();
    assert_eq!(
        s.client.try_register_with_bond(&s.verifier, &100),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn only_the_verifier_or_admin_can_deregister() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 100);
    let stranger = Address::generate(&s.env);
    assert_eq!(
        s.client.try_deregister_verifier(&stranger, &v),
        Err(Ok(Error::Unauthorized))
    );
    s.client.deregister_verifier(&s.admin, &v);
    assert!(!s.client.is_verifier(&v));
}

#[test]
fn deregister_verifier_enforces_explicit_caller_auth() {
    let s = Setup::new();
    let v1 = s.bonded_verifier(1_000, 100);
    let v2 = s.bonded_verifier(1_000, 100);
    let stranger = Address::generate(&s.env);

    // Self-deregistration fails if only admin signed (verifier auth missing)
    let admin_auth_for_self = MockAuth {
        address: &s.admin,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "deregister_verifier",
            args: (v1.clone(), v1.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    let res = s
        .client
        .mock_auths(&[admin_auth_for_self])
        .try_deregister_verifier(&v1, &v1);
    assert_eq!(res.unwrap_err(), Err(InvokeError::Abort));
    assert!(s.client.is_verifier(&v1));

    // Self-deregistration succeeds with verifier auth
    let verifier_auth = MockAuth {
        address: &v1,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "deregister_verifier",
            args: (v1.clone(), v1.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.client
        .mock_auths(&[verifier_auth])
        .deregister_verifier(&v1, &v1);
    assert!(!s.client.is_verifier(&v1));

    // Admin-initiated deregistration fails if only verifier signed (admin auth missing)
    let verifier_auth_for_admin = MockAuth {
        address: &v2,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "deregister_verifier",
            args: (s.admin.clone(), v2.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    let res = s
        .client
        .mock_auths(&[verifier_auth_for_admin])
        .try_deregister_verifier(&s.admin, &v2);
    assert_eq!(res.unwrap_err(), Err(InvokeError::Abort));
    assert!(s.client.is_verifier(&v2));

    // Admin-initiated deregistration succeeds with admin auth
    let admin_auth = MockAuth {
        address: &s.admin,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "deregister_verifier",
            args: (s.admin.clone(), v2.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    s.client
        .mock_auths(&[admin_auth])
        .deregister_verifier(&s.admin, &v2);
    assert!(!s.client.is_verifier(&v2));

    // Stranger cannot deregister even with their own auth
    let v3 = s.bonded_verifier(1_000, 100);
    let stranger_auth = MockAuth {
        address: &stranger,
        invoke: &MockAuthInvoke {
            contract: &s.client.address,
            fn_name: "deregister_verifier",
            args: (stranger.clone(), v3.clone()).into_val(&s.env),
            sub_invokes: &[],
        },
    };
    assert_eq!(
        s.client
            .mock_auths(&[stranger_auth])
            .try_deregister_verifier(&stranger, &v3),
        Err(Ok(Error::Unauthorized))
    );
    assert!(s.client.is_verifier(&v3));
}

#[test]
fn deregistering_an_unregistered_address_fails() {
    let s = Setup::new();
    let nobody = Address::generate(&s.env);
    assert_eq!(
        s.client.try_deregister_verifier(&nobody, &nobody),
        Err(Ok(Error::NotVerifier))
    );
}

#[test]
fn withdrawing_without_a_bond_fails() {
    let s = Setup::new();
    let nobody = Address::generate(&s.env);
    assert_eq!(
        s.client.try_withdraw_bond(&nobody),
        Err(Ok(Error::BondNotFound))
    );
}

#[test]
fn an_active_bond_cannot_be_withdrawn() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 100);
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::BondNotWithdrawable))
    );
}

#[test]
fn admin_removal_moves_bond_to_pending_withdrawal() {
    let s = Setup::new();
    s.client.set_bond_withdraw_delay(&(7 * DAY));
    let v = s.bonded_verifier(1_000, 100);

    s.client.remove_verifier(&s.admin, &v);

    assert!(!s.client.is_verifier(&v));
    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.status, BondStatus::PendingWithdrawal);
    assert_eq!(bond.deregistered_at, s.env.ledger().timestamp());
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::WithdrawDelayNotMet))
    );

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + 7 * DAY);
    assert_eq!(s.client.withdraw_bond(&v), 100);
    assert_eq!(s.token.balance(&v), 1_000);
}

#[test]
fn bond_withdrawal_waits_for_the_delay() {
    let s = Setup::new();
    s.client.set_bond_withdraw_delay(&(7 * DAY));
    let v = s.bonded_verifier(1_000, 100);
    s.client.deregister_verifier(&v, &v);

    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::WithdrawDelayNotMet))
    );

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + 7 * DAY - 1);
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::WithdrawDelayNotMet))
    );

    s.env.ledger().set_timestamp(now + 7 * DAY);
    assert_eq!(s.client.withdraw_bond(&v), 100);
    assert_eq!(s.token.balance(&v), 1_000);
    assert_eq!(s.token.balance(&s.client.address), 0);
    assert_eq!(
        s.client.get_verifier_bond(&v).unwrap().status,
        BondStatus::Withdrawn
    );
}

#[test]
fn bond_withdrawal_delay_saturates_when_timestamp_is_less_than_deregistered_at() {
    let s = Setup::new();
    s.client.set_bond_withdraw_delay(&(7 * DAY));
    let v = s.bonded_verifier(1_000, 100);

    let dereg_time = 100_000;
    s.env.ledger().set_timestamp(dereg_time);
    s.client.deregister_verifier(&v, &v);

    // Ledger timestamp equals deregistered_at: elapsed is 0, delay not met
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::WithdrawDelayNotMet))
    );

    // Ledger timestamp goes backward: saturating subtraction evaluates to 0 without underflow panic
    s.env.ledger().set_timestamp(dereg_time - 100);
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::WithdrawDelayNotMet))
    );

    // When time advances past delay: succeeds
    s.env.ledger().set_timestamp(dereg_time + 7 * DAY);
    assert_eq!(s.client.withdraw_bond(&v), 100);
}

#[test]
fn a_bond_cannot_be_withdrawn_twice() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 100);
    s.client.deregister_verifier(&v, &v);
    s.client.withdraw_bond(&v);
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::BondNotWithdrawable))
    );
}

#[test]
fn verifier_reregistration_preserves_historical_bond_record() {
    let s = Setup::new();
    let v = s.bonded_verifier(2_000, 500);

    // Initial bond is active
    let bond0 = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond0.amount, 500);
    assert_eq!(bond0.status, BondStatus::Active);

    // Cannot re-register while active
    assert_eq!(
        s.client.try_register_with_bond(&v, &600),
        Err(Ok(Error::Unauthorized))
    );

    // Deregister
    s.client.deregister_verifier(&v, &v);
    let bond_pending = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond_pending.status, BondStatus::PendingWithdrawal);

    // Cannot re-register while pending withdrawal
    assert_eq!(
        s.client.try_register_with_bond(&v, &600),
        Err(Ok(Error::Unauthorized))
    );

    // Withdraw bond
    let withdrawn = s.client.withdraw_bond(&v);
    assert_eq!(withdrawn, 500);
    let bond_withdrawn = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond_withdrawn.status, BondStatus::Withdrawn);
    assert_eq!(s.client.get_verifier_bond_nonce(&v), 0);

    // Re-register with new bond amount 600
    s.client.register_with_bond(&v, &600);

    // Archived prior bond preserved
    assert_eq!(s.client.get_verifier_bond_nonce(&v), 1);
    let historical = s.client.get_historical_verifier_bond(&v, &0).unwrap();
    assert_eq!(historical.amount, 500);
    assert_eq!(historical.remaining, 0);
    assert_eq!(historical.status, BondStatus::Withdrawn);

    // New active bond is in place
    let bond1 = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond1.amount, 600);
    assert_eq!(bond1.remaining, 600);
    assert_eq!(bond1.status, BondStatus::Active);
    assert!(s.client.is_verifier(&v));
}

#[test]
fn slashing_moves_the_bond_into_the_recovery_pool_for_donors() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&v);
    let donor = s.donor(500);
    s.client.donate(&donor, &id, &500);

    s.client.slash_verifier(&s.admin, &v, &id, &150);

    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.remaining, 250);
    assert_eq!(bond.status, BondStatus::Active);
    // The slash moves bond custody into recovery without touching raised.
    assert_eq!(s.client.get_campaign(&id).raised, 500);
    assert_eq!(s.client.slashed_recovery(&id), 150);
}

#[test]
fn slashed_bond_is_split_pro_rata_among_refunding_donors() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&v); // Goal 1000
    let donor_a = s.donor(600);
    let donor_b = s.donor(400);
    s.client.donate(&donor_a, &id, &600);
    s.client.donate(&donor_b, &id, &400);
    s.client.approve_milestone(&id, &s.proof()); // 300 released

    s.client.slash_verifier(&s.admin, &v, &id, &200);
    s.client.cancel_campaign(&s.creator, &id);

    // Pool = (1000 - 300) + 200 = 900, split 60/40.
    assert_eq!(s.client.refund(&donor_a, &id), 540);
    assert_eq!(s.client.refund(&donor_b, &id), 360);
    // Only the unslashed remainder of the bond is left in the contract.
    assert_eq!(s.token.balance(&s.client.address), 200);
}

#[test]
fn slashing_the_whole_bond_marks_it_slashed() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&v);
    let donor = s.donor(100);
    s.client.donate(&donor, &id, &100);
    s.client.slash_verifier(&s.admin, &v, &id, &400);
    assert_eq!(
        s.client.get_verifier_bond(&v).unwrap().status,
        BondStatus::Slashed
    );
}

#[test]
fn slash_validates_its_arguments() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign();
    let nobody = Address::generate(&s.env);

    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &id, &0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &nobody, &id, &10),
        Err(Ok(Error::BondNotFound))
    );
    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &id, &401),
        Err(Ok(Error::SlashExceedsBond))
    );
}

#[test]
fn slash_with_unknown_campaign_fails_and_leaves_bond_untouched() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);

    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &9_999, &150),
        Err(Ok(Error::CampaignNotFound))
    );

    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.remaining, 400);
    assert_eq!(bond.status, BondStatus::Active);
}

#[test]
fn a_withdrawn_bond_cannot_be_slashed() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign();
    s.client.deregister_verifier(&v, &v);
    s.client.withdraw_bond(&v);
    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &id, &10),
        Err(Ok(Error::BondNotWithdrawable))
    );
}

#[test]
fn slashing_completed_campaign_fails_and_does_not_deduct_bond() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign();
    let donor = s.donor(1_000);

    s.client.donate(&donor, &id, &1_000);
    s.client.approve_milestone(&id, &s.proof());
    s.client.approve_milestone(&id, &s.proof());
    s.client.approve_milestone(&id, &s.proof());

    assert_eq!(s.client.get_campaign(&id).status, CampaignStatus::Completed);

    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &id, &150),
        Err(Ok(Error::CampaignNotActive))
    );

    // Verify bond is not deducted
    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.remaining, 400);

    // Slashing a cancelled campaign succeeds
    let id_cancelled = s.campaign_for(&v);
    let donor2 = s.donor(100);
    s.client.donate(&donor2, &id_cancelled, &100);
    s.client.cancel_campaign(&s.creator, &id_cancelled);
    assert_eq!(
        s.client.get_campaign(&id_cancelled).status,
        CampaignStatus::Cancelled
    );
    s.client.slash_verifier(&s.admin, &v, &id_cancelled, &100);
    let bond_after = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond_after.remaining, 300);
    assert_eq!(s.client.slashed_recovery(&id_cancelled), 100);
}

// ─── Issue #296: a slash needs the verifier assigned to the campaign ─────────

#[test]
fn slash_requires_the_verifier_to_be_assigned_to_the_campaign() {
    let s = Setup::new();
    let a = s.bonded_verifier(1_000, 400);
    let b = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&a);
    let donor = s.donor(100);
    s.client.donate(&donor, &id, &100);

    // B never supervised this campaign, so the slash must be refused.
    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &b, &id, &100),
        Err(Ok(Error::NotVerifier))
    );
    assert_eq!(s.client.get_verifier_bond(&b).unwrap().remaining, 400);
    assert_eq!(s.client.slashed_recovery(&id), 0);

    // The assigned verifier is still slashable on their own campaign.
    s.client.slash_verifier(&s.admin, &a, &id, &100);
    assert_eq!(s.client.get_verifier_bond(&a).unwrap().remaining, 300);
    assert_eq!(s.client.slashed_recovery(&id), 100);
}

// ─── Issue #297: a slash needs donors worth compensating ─────────────────────

#[test]
fn slash_rejects_campaigns_with_zero_raised_funds() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&v); // No donations yet.

    assert_eq!(
        s.client.try_slash_verifier(&s.admin, &v, &id, &100),
        Err(Ok(Error::InvalidAmount))
    );
    let bond = s.client.get_verifier_bond(&v).unwrap();
    assert_eq!(bond.remaining, 400);
    assert_eq!(bond.status, BondStatus::Active);
    assert_eq!(s.client.slashed_recovery(&id), 0);

    // Once a donor has contributed the slash succeeds again.
    let donor = s.donor(100);
    s.client.donate(&donor, &id, &100);
    s.client.slash_verifier(&s.admin, &v, &id, &100);
    assert_eq!(s.client.get_verifier_bond(&v).unwrap().remaining, 300);
    assert_eq!(s.client.slashed_recovery(&id), 100);
}

// ─── Issue #177: Bond withdrawal delay upper bound ───────────────────────────

#[test]
fn bond_withdraw_delay_is_capped_at_90_days() {
    let s = Setup::new();

    // 0 days succeeds
    s.client.set_bond_withdraw_delay(&0);
    assert_eq!(s.client.bond_withdraw_delay(), 0);

    // Exactly 90 days succeeds
    let max_delay = 90 * DAY;
    assert_eq!(max_delay, crate::MAX_BOND_WITHDRAW_DELAY);
    s.client.set_bond_withdraw_delay(&max_delay);
    assert_eq!(s.client.bond_withdraw_delay(), max_delay);

    // 90 days + 1 second fails with InvalidAmount
    assert_eq!(
        s.client.try_set_bond_withdraw_delay(&(max_delay + 1)),
        Err(Ok(Error::InvalidAmount))
    );

    // 91 days fails with InvalidAmount
    assert_eq!(
        s.client.try_set_bond_withdraw_delay(&(91 * DAY)),
        Err(Ok(Error::InvalidAmount))
    );

    // u64::MAX fails with InvalidAmount
    assert_eq!(
        s.client.try_set_bond_withdraw_delay(&u64::MAX),
        Err(Ok(Error::InvalidAmount))
    );

    // Stored delay remains unchanged at 90 days
    assert_eq!(s.client.bond_withdraw_delay(), max_delay);
}

#[test]
fn set_bond_requirement_emits_bond_requirement_updated_event() {
    use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short, xdr::ContractEventBody};

    let s = Setup::new();

    s.client.set_bond_requirement(&500);
    let first_events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        first_events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 1 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| <(i128, i128)>::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("bd_req")) && data == Some((0, 500))
        }),
        "expected BondRequirementUpdated event with (0, 500)"
    );

    s.client.set_bond_requirement(&1_000);
    let second_events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        second_events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 1 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| <(i128, i128)>::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("bd_req")) && data == Some((500, 1_000))
        }),
        "expected BondRequirementUpdated event with (500, 1_000)"
    );
}

#[test]
fn set_bond_withdraw_delay_emits_event() {
    use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short};

    let s = Setup::new();
    let seven_days = 7 * DAY; // 604_800

    s.client.set_bond_withdraw_delay(&seven_days);

    let events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        events.events().iter().any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 1 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| <(u64, u64)>::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("bd_dly")) && data == Some((0, seven_days))
        }),
        "expected BondWithdrawDelayUpdated event with old=0, new=604800"
    );

    let fourteen_days = 14 * DAY;
    s.client.set_bond_withdraw_delay(&fourteen_days);

    let events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        events.events().iter().any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 1 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let data = Val::try_from_val(&s.env, &body.data)
                .ok()
                .and_then(|v| <(u64, u64)>::try_from_val(&s.env, &v).ok());
            topic0 == Ok(symbol_short!("bd_dly")) && data == Some((seven_days, fourteen_days))
        }),
        "expected BondWithdrawDelayUpdated event with old=604800, new=1209600"
    );
}

#[test]
fn slashing_preserves_contract_token_accounting_invariant() {
    let s = Setup::new();
    let v1 = s.bonded_verifier(1_000, 400);
    let v2 = s.bonded_verifier(1_000, 300);

    let c0 = s.campaign_for(&v1); // goal 1000
    let c1 = s.campaign(); // goal 1000

    let donor_a = s.donor(600);
    let donor_b = s.donor(400);
    let donor_c = s.donor(500);

    s.client.donate(&donor_a, &c0, &600);
    s.client.donate(&donor_b, &c0, &400);
    s.client.donate(&donor_c, &c1, &500);

    // Release milestone 0 (300) on c0.
    s.client.approve_milestone(&c0, &s.proof());

    let assert_invariant = |expected_bonded: i128| {
        let actual = s.token.balance(&s.client.address);
        let obligations = s.client.total_obligations(&s.token.address);
        assert_eq!(s.client.total_bonded(), expected_bonded);
        assert_eq!(actual, obligations);
    };

    // Before slashing: bonds (400 + 300 = 700) + c0 escrow (700) + c1 escrow (500) = 1900.
    assert_invariant(700);
    assert_eq!(s.token.balance(&s.client.address), 1_900);

    // Slash v1 for 150 tokens on c0: physical balance is unchanged, 150 moves from bond
    // custody to c0's slashed recovery pool without double-counting.
    s.client.slash_verifier(&s.admin, &v1, &c0, &150);

    let bond1 = s.client.get_verifier_bond(&v1).unwrap();
    let bond2 = s.client.get_verifier_bond(&v2).unwrap();
    let camp0 = s.client.get_campaign(&c0);
    let camp1 = s.client.get_campaign(&c1);
    assert_eq!(bond1.remaining, 250);
    assert_eq!(s.client.slashed_recovery(&c0), 150);
    assert_eq!(camp0.raised, 1_000);
    assert_eq!(
        s.token.balance(&s.client.address),
        bond1.remaining
            + bond2.remaining
            + (camp0.raised - camp0.released)
            + s.client.slashed_recovery(&c0)
            + (camp1.raised - camp1.released)
    );
    assert_invariant(550);

    // Cancel c0 and refund donors sequentially; invariant holds after every step.
    s.client.cancel_campaign(&s.creator, &c0);
    let refund_a = s.client.refund(&donor_a, &c0); // 600 * (700 + 150) / 1000 = 510
    assert_eq!(refund_a, 510);
    assert_invariant(550);

    let refund_b = s.client.refund(&donor_b, &c0); // 400 * (700 + 150) / 1000 = 340
    assert_eq!(refund_b, 340);
    assert_invariant(550);

    // Withdraw v1 and v2 remaining bonds after deregistration.
    s.client.deregister_verifier(&v1, &v1);
    s.client.deregister_verifier(&v2, &v2);
    assert_eq!(s.client.withdraw_bond(&v1), 250);
    assert_invariant(300);
    assert_eq!(s.client.withdraw_bond(&v2), 300);
    assert_invariant(0);
    assert_eq!(s.token.balance(&s.client.address), 500);
}

// ─── #337: PendingWithdrawal bonds cannot be reactivated ────────────────────

#[test]
fn add_verifier_rejects_a_bond_in_pending_withdrawal() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 100);
    s.client.deregister_verifier(&v, &v);
    assert!(!s.client.is_verifier(&v));
    assert_eq!(
        s.client.get_verifier_bond(&v).unwrap().status,
        BondStatus::PendingWithdrawal
    );

    assert_eq!(
        s.client.try_add_verifier(&s.admin, &v),
        Err(Ok(Error::BondNotWithdrawable))
    );
    assert!(!s.client.is_verifier(&v));

    // Re-bonding is also refused until the existing bond is settled.
    assert_eq!(
        s.client.try_register_with_bond(&v, &100),
        Err(Ok(Error::Unauthorized))
    );
}

#[test]
fn an_active_verifier_cannot_withdraw_a_pending_withdrawal_bond() {
    let s = Setup::new();
    s.client.set_bond_withdraw_delay(&DAY);
    let v = s.bonded_verifier(1_000, 100);
    s.client.deregister_verifier(&v, &v);

    // Forge the inconsistent state the #337 bug allowed: an active verifier
    // whose bond is already in PendingWithdrawal.
    s.env.as_contract(&s.client.address, || {
        crate::storage::set_verifier(&s.env, &v, true);
    });

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + DAY);
    assert_eq!(
        s.client.try_withdraw_bond(&v),
        Err(Ok(Error::BondNotWithdrawable))
    );
    assert_eq!(s.client.get_verifier_bond(&v).unwrap().remaining, 100);
}
