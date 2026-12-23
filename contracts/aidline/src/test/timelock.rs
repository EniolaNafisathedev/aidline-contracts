use super::*;

use crate::{TIMELOCK_DELAY, TIMELOCK_GRACE_PERIOD, TimelockedAction};

// ─── Timelock for sensitive admin actions (issue #113) ───────────────────────

#[test]
fn queued_action_waits_for_the_delay_then_runs() {
    let s = Setup::new();
    let id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondRequirement(500));
    assert!(!s.env.events().all().events().is_empty(), "queue event");

    let eta = s.client.queued_action(&id).unwrap().eta;
    assert_eq!(eta, s.env.ledger().timestamp() + TIMELOCK_DELAY);
    assert_eq!(
        s.client.try_execute_action(&id),
        Err(Ok(Error::TimelockNotReady))
    );

    s.env.ledger().set_timestamp(eta - 1);
    assert_eq!(
        s.client.try_execute_action(&id),
        Err(Ok(Error::TimelockNotReady))
    );
    assert_eq!(s.client.bond_requirement(), 0);

    s.env.ledger().set_timestamp(eta);
    s.client.execute_action(&id);
    assert!(!s.env.events().all().events().is_empty(), "execute event");
    assert_eq!(s.client.bond_requirement(), 500);
    assert!(s.client.queued_action(&id).is_none());
    assert_eq!(
        s.client.try_execute_action(&id),
        Err(Ok(Error::ActionNotFound))
    );
}

#[test]
fn invalid_parameters_are_rejected_when_queued() {
    let s = Setup::new();
    assert_eq!(s.client.try_queue_action(&s.admin, &TimelockedAction::SetBondRequirement(-5)), Err(Ok(Error::InvalidAmount)));
    assert_eq!(s.client.try_queue_action(&s.admin, &TimelockedAction::SetBondWithdrawDelay(91 * DAY)), Err(Ok(Error::InvalidAmount)));
    assert_eq!(s.client.try_queue_action(&s.admin, &TimelockedAction::SlashVerifier(s.verifier.clone(), 0, 0)), Err(Ok(Error::InvalidAmount)));
    assert!(s.client.try_queue_action(&s.admin, &TimelockedAction::ReassignVerifier(999, s.verifier.clone())).is_err());
}

#[test]
fn enforcement_blocks_direct_sensitive_calls_but_queued_calls_work() {
    let s = Setup::new();
    let id = s.campaign();
    let replacement = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &replacement);
    s.client.enable_timelock();
    assert_eq!(s.client.try_reassign_verifier(&id, &replacement), Err(Ok(Error::Unauthorized)));
    let action = s.client.queue_action(&s.admin, &TimelockedAction::ReassignVerifier(id, replacement.clone()));
    s.env.ledger().set_timestamp(s.env.ledger().timestamp() + TIMELOCK_DELAY);
    s.client.execute_action(&action);
    assert_eq!(s.client.get_campaign(&id).verifier, replacement);
}

#[test]
fn queued_action_expires_after_the_grace_period() {
    let s = Setup::new();
    let id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondWithdrawDelay(DAY));
    let eta = s.client.queued_action(&id).unwrap().eta;

    s.env.ledger().set_timestamp(eta + TIMELOCK_GRACE_PERIOD);
    s.client.execute_action(&id);
    assert_eq!(s.client.bond_withdraw_delay(), DAY);

    let late = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondWithdrawDelay(2 * DAY));
    let late_eta = s.client.queued_action(&late).unwrap().eta;
    s.env
        .ledger()
        .set_timestamp(late_eta + TIMELOCK_GRACE_PERIOD + 1);
    assert_eq!(
        s.client.try_execute_action(&late),
        Err(Ok(Error::ActionExpired))
    );
    assert_eq!(s.client.bond_withdraw_delay(), DAY);
}

#[test]
fn admin_can_cancel_a_queued_action() {
    let s = Setup::new();
    let id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondRequirement(500));

    s.client.cancel_action(&id);
    assert!(!s.env.events().all().events().is_empty(), "cancel event");
    assert!(s.client.queued_action(&id).is_none());

    let eta_passed = s.env.ledger().timestamp() + TIMELOCK_DELAY;
    s.env.ledger().set_timestamp(eta_passed);
    assert_eq!(
        s.client.try_execute_action(&id),
        Err(Ok(Error::ActionNotFound))
    );
    assert_eq!(
        s.client.try_cancel_action(&id),
        Err(Ok(Error::ActionNotFound))
    );
    assert_eq!(s.client.bond_requirement(), 0);
}

#[test]
fn queued_slash_runs_the_normal_slash_logic_after_the_delay() {
    let s = Setup::new();
    let v = s.bonded_verifier(1_000, 400);
    let id = s.campaign_for(&v);
    let donor = s.donor(100);
    s.client.donate(&donor, &id, &100);

    let action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::SlashVerifier(v.clone(), id, 150),
    );
    assert_eq!(s.client.get_verifier_bond(&v).unwrap().remaining, 400);

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    s.client.execute_action(&action);

    assert_eq!(s.client.get_verifier_bond(&v).unwrap().remaining, 250);
    assert_eq!(s.client.slashed_recovery(&id), 150);
}

#[test]
fn queued_reassignment_runs_after_the_delay() {
    let s = Setup::new();
    let id = s.campaign();
    let new_verifier = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &new_verifier);

    let action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::ReassignVerifier(id, new_verifier.clone()),
    );
    assert_eq!(s.client.get_campaign(&id).verifier, s.verifier);

    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    s.client.execute_action(&action);
    assert_eq!(s.client.get_campaign(&id).verifier, new_verifier);
}

// ─── #327: privileged config changes are timelockable ──────────────────────

#[test]
fn queued_treasury_fee_and_slasher_changes_execute_after_the_delay() {
    let s = Setup::new();
    let treasury = Address::generate(&s.env);
    let slasher = Address::generate(&s.env);

    let treasury_id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetTreasury(treasury.clone()));
    let slasher_id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetSlasher(slasher.clone()));
    let fee_id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetPlatformFee(150));

    let eta = s.client.queued_action(&fee_id).unwrap().eta;
    assert_eq!(
        s.client.try_execute_action(&treasury_id),
        Err(Ok(Error::TimelockNotReady))
    );
    s.env
        .ledger()
        .set_timestamp(eta + TIMELOCK_GRACE_PERIOD + 1);
    assert_eq!(
        s.client.try_execute_action(&slasher_id),
        Err(Ok(Error::ActionExpired))
    );

    s.env.ledger().set_timestamp(eta);
    s.client.execute_action(&treasury_id);
    s.client.execute_action(&fee_id);
    s.client.execute_action(&slasher_id);

    assert_eq!(s.client.treasury(), Some(treasury));
    assert_eq!(s.client.platform_fee(), 150);
    assert_eq!(s.client.get_slasher(), slasher);
}

#[test]
fn queued_upgrade_runs_the_direct_path_checks() {
    let s = Setup::new();
    let zero = soroban_sdk::BytesN::from_array(&s.env, &[0u8; 32]);
    let id = s
        .client
        .queue_action(&s.admin, &TimelockedAction::Upgrade(zero));

    let eta = s.client.queued_action(&id).unwrap().eta;
    s.env.ledger().set_timestamp(eta);
    assert_eq!(
        s.client.try_execute_action(&id),
        Err(Ok(Error::InvalidAmount))
    );
    // A failed execution rolls back, so the action stays queued for a retry.
    assert!(s.client.queued_action(&id).is_some());
}

#[test]
fn non_admin_cannot_queue_privileged_config_changes() {
    let s = Setup::new();
    let outsider = Address::generate(&s.env);
    let treasury = Address::generate(&s.env);
    let slasher = Address::generate(&s.env);
    let zero = soroban_sdk::BytesN::from_array(&s.env, &[0u8; 32]);

    for action in [
        TimelockedAction::Upgrade(zero),
        TimelockedAction::SetPlatformFee(100),
        TimelockedAction::SetTreasury(treasury),
        TimelockedAction::SetSlasher(slasher),
    ] {
        assert_eq!(
            s.client.try_queue_action(&outsider, &action),
            Err(Ok(Error::Unauthorized)),
            "outsider must not queue {action:?}"
        );
    }
}

#[test]
fn queued_update_beneficiary_pays_new_address_and_emits_event() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &1_000);

    // Approve milestone 0: pays original beneficiary (600).
    let proof = String::from_str(&s.env, "https://proof.example/0");
    s.client.approve_milestone(&id, &proof);
    assert_eq!(s.token.balance(&s.beneficiary), 600);

    // Queue and execute beneficiary recovery.
    let new_beneficiary = Address::generate(&s.env);
    let action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::UpdateBeneficiary(id, new_beneficiary.clone()),
    );
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    s.client.execute_action(&action);

    assert_eq!(s.client.get_campaign(&id).beneficiary, new_beneficiary);
    let events = s.env.events().all().filter_by_contract(&s.client.address);
    let expected_topic = soroban_sdk::symbol_short!("ben_upd");
    assert!(
        events.events().iter().any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            !body.topics.is_empty()
                && soroban_sdk::Symbol::try_from_val(&s.env, &body.topics[0])
                    == Ok(expected_topic.clone())
        }),
        "BeneficiaryUpdated event not emitted"
    );

    // Approve milestone 1: pays new beneficiary (400), old beneficiary unchanged.
    let proof1 = String::from_str(&s.env, "https://proof.example/1");
    s.client.approve_milestone(&id, &proof1);
    assert_eq!(s.token.balance(&new_beneficiary), 400);
    assert_eq!(s.token.balance(&s.beneficiary), 600);
}

#[test]
fn queued_update_beneficiary_rejects_conflict_of_interest_and_inactive_campaign() {
    let s = Setup::new();
    let id = s.campaign();

    // Conflict of interest: verifier cannot become beneficiary.
    let coi_action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::UpdateBeneficiary(id, s.verifier.clone()),
    );
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    assert_eq!(
        s.client.try_execute_action(&coi_action),
        Err(Ok(Error::ConflictOfInterest))
    );

    // Contract address cannot become beneficiary.
    let contract_action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::UpdateBeneficiary(id, s.client.address.clone()),
    );
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    assert_eq!(
        s.client.try_execute_action(&contract_action),
        Err(Ok(Error::Unauthorized))
    );

    // Inactive (cancelled) campaign cannot update beneficiary.
    let new_beneficiary = Address::generate(&s.env);
    let inactive_action = s.client.queue_action(
        &s.admin,
        &TimelockedAction::UpdateBeneficiary(id, new_beneficiary),
    );
    s.client.cancel_campaign(&s.creator, &id);
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    assert_eq!(
        s.client.try_execute_action(&inactive_action),
        Err(Ok(Error::CampaignNotActive))
    );
}
