// ─── Issue #118: schema versioning ───────────────────────────────────────────

use super::*;
use crate::SCHEMA_VERSION;
use crate::types::DataKey;
use crate::{Role, TimelockedAction};

/// Rewrites the stored state as an older build (before versioning) left it.
fn downgrade_to_unversioned(s: &Setup) {
    s.env.as_contract(&s.client.address, || {
        s.env.storage().instance().remove(&DataKey::SchemaVersion);
    });
}

#[test]
fn fresh_deploys_start_at_the_current_version() {
    let s = Setup::new();
    assert_eq!(s.client.schema_version(), SCHEMA_VERSION);
    let id = s.campaign();
    let donor = s.donor(100);
    s.client.donate(&donor, &id, &100);
}

#[test]
fn calls_fail_while_a_migration_is_pending_and_migrate_fixes_it() {
    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &100);

    downgrade_to_unversioned(&s);
    assert_eq!(s.client.schema_version(), 0);

    // State-changing entry points refuse to run, reads still work.
    assert_eq!(
        s.client.try_donate(&donor, &id, &100),
        Err(Ok(Error::MigrationPending))
    );
    assert_eq!(
        s.client.try_create_campaign(
            &s.creator,
            &s.beneficiary,
            &s.verifier,
            &s.token.address,
            &CampaignKind::Emergency,
            &String::from_str(&s.env, "ipfs://pending"),
            &(s.env.ledger().timestamp() + 30 * DAY),
            &vec![&s.env, 300, 300, 400],
        ),
        Err(Ok(Error::MigrationPending))
    );
    assert_eq!(s.client.get_campaign(&id).raised, 100);

    // The old data survives the migration untouched.
    assert_eq!(s.client.migrate(), SCHEMA_VERSION);
    assert!(!s.env.events().all().events().is_empty(), "Migrated event");
    assert_eq!(s.client.schema_version(), SCHEMA_VERSION);
    assert_eq!(s.client.get_campaign(&id).raised, 100);
    assert_eq!(s.client.donate(&donor, &id, &100), 100);
    assert_eq!(s.client.get_campaign(&id).raised, 200);
}

#[test]
fn migrate_is_idempotent_and_admin_only() {
    let s = Setup::new();
    let id = s.campaign();
    let before = s.client.get_campaign(&id);

    assert_eq!(s.client.migrate(), SCHEMA_VERSION);
    assert_eq!(s.client.migrate(), SCHEMA_VERSION);
    assert!(!s.env.events().all().events().is_empty(), "Migrated event");
    assert_eq!(s.client.get_campaign(&id), before);

    downgrade_to_unversioned(&s);
    assert!(s.client.mock_auths(&[]).try_migrate().is_err());
    assert_eq!(s.client.schema_version(), 0);
}

// ─── Issue #298: every mutating entry point is gated on the schema ───────────

#[test]
fn every_mutating_entry_point_refuses_to_run_while_a_migration_is_pending() {
    // Each try_ call has its own result type, so the expectation is spelled
    // out at every call site rather than bound to one value.
    macro_rules! assert_pending {
        ($expr:expr) => {
            assert_eq!($expr, Err(Ok(Error::MigrationPending)));
        };
    }

    let s = Setup::new();
    let id = s.campaign();
    let donor = s.donor(1_000);
    s.client.donate(&donor, &id, &100);

    downgrade_to_unversioned(&s);
    assert_eq!(s.client.schema_version(), 0);

    let outsider = Address::generate(&s.env);
    let uri = String::from_str(&s.env, "ipfs://pending-gate");

    // Campaign lifecycle.
    assert_pending!(s.client.try_cancel_campaign(&s.creator, &id));
    assert_pending!(
        s.client
            .try_cancel_campaign_with_reason(&s.creator, &id, &uri)
    );
    assert_pending!(s.client.try_vote_cancel(&donor, &id));
    assert_pending!(s.client.try_withdraw_cancel_vote(&donor, &id));
    assert_pending!(s.client.try_execute_vote_cancel(&id));
    assert_pending!(s.client.try_claim_streamed(&id));
    assert_pending!(s.client.try_block_milestone(&s.admin, &id));
    assert_pending!(s.client.try_reassign_verifier(&id, &outsider));
    assert_pending!(s.client.try_return_sponsor_pool(&outsider, &id));
    assert_pending!(s.client.try_rollover_refund(&donor, &id, &id));

    // Timelock.
    assert_pending!(
        s.client
            .try_queue_action(&s.admin, &TimelockedAction::SetBondRequirement(500))
    );
    assert_pending!(s.client.try_cancel_action(&0));
    assert_pending!(s.client.try_execute_action(&0));

    // Bonds and verifiers.
    assert_pending!(s.client.try_withdraw_bond(&s.verifier));
    assert_pending!(s.client.try_deregister_verifier(&s.admin, &s.verifier));
    assert_pending!(
        s.client
            .try_slash_verifier(&s.admin, &s.verifier, &id, &100)
    );
    assert_pending!(s.client.try_add_verifier(&s.admin, &outsider));
    assert_pending!(s.client.try_remove_verifier(&s.admin, &s.verifier));
    assert_pending!(
        s.client
            .try_set_verifier_profile(&s.admin, &s.verifier, &uri)
    );
    assert_pending!(s.client.try_cancel_pledge(&donor, &0));

    // Roles and admin configuration.
    assert_pending!(s.client.try_grant_role(&Role::VerifierManager, &outsider));
    assert_pending!(s.client.try_revoke_role(&Role::VerifierManager, &outsider));
    assert_pending!(s.client.try_set_slasher(&outsider));
    assert_pending!(s.client.try_set_platform_fee(&0));
    assert_pending!(s.client.try_set_treasury(&outsider));
    assert_pending!(s.client.try_sweep_dust(&s.token.address, &outsider));
    assert_pending!(s.client.try_add_allowed_token(&outsider));
    assert_pending!(s.client.try_remove_allowed_token(&s.token.address));
    assert_pending!(s.client.try_set_bond_requirement(&0));
    assert_pending!(s.client.try_set_bond_withdraw_delay(&0));

    // Reads and migration itself stay available while the gate is closed.
    assert_eq!(s.client.get_campaign(&id).raised, 100);
    assert_eq!(s.client.migrate(), SCHEMA_VERSION);
    assert!(s.client.try_cancel_campaign(&s.creator, &id).is_ok());
}
