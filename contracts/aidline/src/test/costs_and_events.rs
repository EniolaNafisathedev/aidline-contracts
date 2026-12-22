use super::*;
use crate::{Beneficiary, Role, TIMELOCK_DELAY, TimelockedAction};
use soroban_sdk::{Symbol, TryFromVal, Val, symbol_short, xdr::ContractEventBody};

fn assert_event_topic(s: &Setup, expected: Symbol) {
    let events = s.env.events().all().filter_by_contract(&s.client.address);
    assert!(
        events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            !body.topics.is_empty()
                && Symbol::try_from_val(&s.env, &body.topics[0]) == Ok(expected.clone())
        }),
        "expected contract event topic was not emitted"
    );
}

// ─── Issue #24 Tests: Resource Cost Measurements ──────────────────────────────

#[test]
fn test_measure_resource_costs() {
    let s = Setup::new();
    let env = &s.env;
    let donor = s.donor(5000);

    // 1. create_campaign
    env.cost_estimate().budget().reset_default();
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(env, "ipfs://cost-test"),
        &(env.ledger().timestamp() + 30 * DAY),
        &vec![env, 1000, 1000],
    );
    let create_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let create_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(create_cpu > 0 && create_mem > 0);
    std::println!("create_campaign: cpu={create_cpu} mem={create_mem}");

    // 2. donate (fund fully so later steps succeed)
    env.cost_estimate().budget().reset_default();
    s.client.donate(&donor, &id, &2000);
    let donate_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let donate_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(donate_cpu > 0 && donate_mem > 0);
    std::println!("donate: cpu={donate_cpu} mem={donate_mem}");

    // 3. emergency_fast_track
    env.cost_estimate().budget().reset_default();
    s.client.emergency_fast_track(&id);
    let fast_track_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let fast_track_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(fast_track_cpu > 0 && fast_track_mem > 0);
    std::println!("emergency_fast_track: cpu={fast_track_cpu} mem={fast_track_mem}");

    // 4. approve_milestone (milestone 0 = 1000, advance = 400, remaining = 600)
    env.cost_estimate().budget().reset_default();
    s.client.approve_milestone(&id, &s.proof());
    let approve_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let approve_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(approve_cpu > 0 && approve_mem > 0);
    std::println!("approve_milestone: cpu={approve_cpu} mem={approve_mem}");

    // 5. cancel_campaign (create a new campaign to cancel)
    let id2 = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(env, "ipfs://cost-cancel"),
        &(env.ledger().timestamp() + 30 * DAY),
        &vec![env, 500],
    );
    env.cost_estimate().budget().reset_default();
    s.client.cancel_campaign(&s.creator, &id2);
    let cancel_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let cancel_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(cancel_cpu > 0 && cancel_mem > 0);
    std::println!("cancel_campaign: cpu={cancel_cpu} mem={cancel_mem}");

    // 6. refund, pass deadline so refund is available on the original campaign
    s.pass_deadline();
    env.cost_estimate().budget().reset_default();
    s.client.refund(&donor, &id);
    let refund_cpu = env.cost_estimate().budget().cpu_instruction_cost();
    let refund_mem = env.cost_estimate().budget().memory_bytes_cost();
    assert!(refund_cpu > 0 && refund_mem > 0);
    std::println!("refund: cpu={refund_cpu} mem={refund_mem}");

    // Maintainers: to regenerate the resource-cost table, run this test with
    // `cargo test test_measure_resource_costs -- --nocapture` and insert
    // the output costs into `docs/ARCHITECTURE.md`.
}

// ─── Issue #25 Tests: Assert Events ───────────────────────────────────────────

#[test]
fn test_events_emitted() {
    let s = Setup::new();
    let donor = s.donor(1_000);

    // CampaignCreated (`created`)
    let id = s.campaign();
    assert_event_topic(&s, symbol_short!("created"));
    let created_events = s.env.events().all().filter_by_contract(&s.client.address);
    let created_campaign = s.client.get_campaign(&id);
    assert!(
        created_events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 2 {
                return false;
            }
            let topic0 = Symbol::try_from_val(&s.env, &body.topics[0]);
            let topic1 = Val::try_from_val(&s.env, &body.topics[1])
                .ok()
                .and_then(|v| u64::try_from_val(&s.env, &v).ok());
            let data = Val::try_from_val(&s.env, &body.data).ok().and_then(|v| {
                <(Address, Address, Address, CampaignKind, i128, u64, i128)>::try_from_val(
                    &s.env, &v,
                )
                .ok()
            });
            topic0 == Ok(symbol_short!("created"))
                && topic1 == Some(id)
                && data
                    == Some((
                        s.creator.clone(),
                        s.beneficiary.clone(),
                        s.verifier.clone(),
                        CampaignKind::Emergency,
                        1_000,
                        created_campaign.deadline,
                        0,
                    ))
        }),
        "expected CampaignCreated event with beneficiary and verifier payload"
    );

    // MetadataUpdated (`meta_upd`) on unfunded campaign
    s.client
        .update_metadata(&id, &String::from_str(&s.env, "ipfs://updated-meta"));
    assert_event_topic(&s, symbol_short!("meta_upd"));

    // Donated (`donated`)
    s.client.donate(&donor, &id, &500);
    assert!(
        has_topic_3(
            &s.env,
            &s.client.address,
            symbol_short!("donated"),
            id,
            donor.clone()
        ),
        "Donated topic mismatch"
    );

    // EmergencyAdvanceReleased (`em_adv`)
    s.client.emergency_fast_track(&id);
    assert!(
        has_topic_3(
            &s.env,
            &s.client.address,
            symbol_short!("em_adv"),
            id,
            s.verifier.clone()
        ),
        "EmergencyAdvanceReleased topic mismatch"
    );

    // MilestoneApproved (`approved`), PledgeSettlement (`pl_settl`), MilestoneReleased (`released`)
    s.client.donate(&donor, &id, &500);
    s.client.approve_milestone(&id, &s.proof());
    assert_event_topic(&s, symbol_short!("approved"));
    assert_event_topic(&s, symbol_short!("pl_settl"));
    assert_event_topic(&s, symbol_short!("released"));
    assert_milestone_released_event(
        &s.env,
        &s.client.address,
        &crate::events::MilestoneReleased {
            campaign_id: id,
            index: 0,
            amount: 300,
            fee: 0,
            net_transferred: 100,
            proof_uri: s.proof(),
            cumulative_released: 300,
            is_completed: false,
        },
    );

    // CampaignExtended (`cmp_ext`)
    let extended_deadline = s.env.ledger().timestamp() + 40 * DAY;
    s.client.extend_deadline(&id, &extended_deadline);
    assert_event_topic(&s, symbol_short!("cmp_ext"));

    // CampaignCancelled (`canceled`), Refunded (`refunded`), CampaignArchived (`archived`)
    let id2 = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s.env, "ipfs://ev-cancel"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 500],
    );
    let donor2 = s.donor(500);
    s.client.donate(&donor2, &id2, &100);
    s.client.cancel_campaign(&s.creator, &id2);
    assert_event_topic(&s, symbol_short!("canceled"));
    assert_campaign_cancelled_event(&s.env, &s.client.address, id2, &s.creator, 100);

    // CampaignCancelled (`canceled`) also emits admin address when admin cancels.
    let id_admin_cancel = s.campaign();
    s.client.cancel_campaign(&s.admin, &id_admin_cancel);
    assert_campaign_cancelled_event(&s.env, &s.client.address, id_admin_cancel, &s.admin, 0);

    s.client.refund(&donor2, &id2);
    assert!(
        has_topic_3(
            &s.env,
            &s.client.address,
            symbol_short!("refunded"),
            id2,
            donor2.clone()
        ),
        "Refunded topic mismatch"
    );

    s.client.archive_campaign(&id2);
    assert_event_topic(&s, symbol_short!("archived"));

    // CampaignCancelledWithReason (`canceled`)
    let id_reason = s.campaign();
    s.client.cancel_campaign_with_reason(
        &s.creator,
        &id_reason,
        &String::from_str(&s.env, "ipfs://cancel-reason"),
    );
    assert_event_topic(&s, symbol_short!("canceled"));

    // MilestoneRejected (`ml_rej`)
    let id_rej = s.campaign();
    s.client
        .reject_milestone(&id_rej, &1, &String::from_str(&s.env, "ipfs://rejected"));
    assert_event_topic(&s, symbol_short!("ml_rej"));

    // RoleGranted (`role_grnt`), RoleRevoked (`role_rvk`)
    let manager = Address::generate(&s.env);
    s.client.grant_role(&Role::VerifierManager, &manager);
    assert_event_topic(&s, symbol_short!("role_grnt"));
    s.client.revoke_role(&Role::VerifierManager, &manager);
    assert_event_topic(&s, symbol_short!("role_rvk"));

    // VerifierUpdated (`verifier`), VerifierProfileUpdated (`vf_prof`), VerifierReassigned (`vf_reass`)
    let v2 = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &v2);
    assert_event_topic(&s, symbol_short!("verifier"));
    s.client.set_verifier_profile(
        &s.admin,
        &v2,
        &String::from_str(&s.env, "ipfs://verifier-profile"),
    );
    assert_event_topic(&s, symbol_short!("vf_prof"));
    s.client.reassign_verifier(&id, &v2);
    assert_event_topic(&s, symbol_short!("vf_reass"));
    let v_temp = Address::generate(&s.env);
    s.client.add_verifier(&s.admin, &v_temp);
    s.client.remove_verifier(&s.admin, &v_temp);
    assert_event_topic(&s, symbol_short!("verifier"));

    // PlatformFeeUpdated (`fee_upd`), TreasuryUpdated (`tres_upd`)
    s.client.set_platform_fee(&100);
    assert_event_topic(&s, symbol_short!("fee_upd"));
    let treasury = Address::generate(&s.env);
    s.client.set_treasury(&treasury);
    assert_event_topic(&s, symbol_short!("tres_upd"));

    // TokenAllowlistUpdated (`tok_allow`)
    let extra_token = Address::generate(&s.env);
    s.client.add_allowed_token(&extra_token);
    assert_event_topic(&s, symbol_short!("tok_allow"));
    s.client.remove_allowed_token(&extra_token);
    assert_event_topic(&s, symbol_short!("tok_allow"));

    // ContractPaused (`paused`), ContractUnpaused (`unpaused`)
    s.client.pause();
    assert_event_topic(&s, symbol_short!("paused"));
    s.client.unpause();
    assert_event_topic(&s, symbol_short!("unpaused"));

    // SlasherChanged (`slasher`), Migrated (`migrated`)
    let slasher = Address::generate(&s.env);
    s.client.set_slasher(&slasher);
    assert_event_topic(&s, symbol_short!("slasher"));
    s.client.migrate();
    assert_event_topic(&s, symbol_short!("migrated"));

    // AdminProposed (`adm_prop`), AdminAccepted (`adm_acc`), AdminChanged (`adm_chng`)
    let candidate1 = Address::generate(&s.env);
    s.client.nominate_admin(&candidate1);
    assert_event_topic(&s, symbol_short!("adm_prop"));
    let candidate2 = Address::generate(&s.env);
    s.client.propose_admin(&candidate2);
    assert_event_topic(&s, symbol_short!("adm_prop"));
    s.client.accept_admin();
    assert_event_topic(&s, symbol_short!("adm_acc"));
    assert_event_topic(&s, symbol_short!("adm_chng"));
    let final_admin = Address::generate(&s.env);
    s.client.set_admin(&final_admin);
    assert_event_topic(&s, symbol_short!("adm_chng"));

    // ActionQueued (`tl_queue`), ActionCancelled (`tl_cancel`), ActionExecuted (`tl_exec`)
    let q1 = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondWithdrawDelay(0));
    assert_event_topic(&s, symbol_short!("tl_queue"));
    s.client.cancel_action(&q1);
    assert_event_topic(&s, symbol_short!("tl_cancel"));
    let q2 = s
        .client
        .queue_action(&s.admin, &TimelockedAction::SetBondWithdrawDelay(0));
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + TIMELOCK_DELAY);
    s.client.execute_action(&q2);
    assert_event_topic(&s, symbol_short!("tl_exec"));

    // Fresh fixture for bond, matching, pledge, split, challenge window, stream, vote, and upgrade events.
    let s2 = Setup::new();

    // BondRequirementUpdated (`bd_req`), VerifierBondPosted (`vb_post`), BondSlashed (`vb_slash`), VerifierDeregistered (`vb_dereg`), BondWithdrawn (`vb_withd`)
    s2.client.set_bond_requirement(&500);
    assert_event_topic(&s2, symbol_short!("bd_req"));
    let bonded = s2.donor(1_000);
    s2.client.register_with_bond(&bonded, &500);
    assert_event_topic(&s2, symbol_short!("vb_post"));
    let id_bond = s2.campaign_for(&bonded);
    let bond_donor = s2.donor(100);
    s2.client.donate(&bond_donor, &id_bond, &100);
    s2.client.slash_verifier(&s2.admin, &bonded, &id_bond, &100);
    assert_event_topic(&s2, symbol_short!("vb_slash"));
    s2.client.cancel_campaign(&s2.creator, &id_bond);
    s2.client.deregister_verifier(&bonded, &bonded);
    assert_event_topic(&s2, symbol_short!("vb_dereg"));
    s2.client.withdraw_bond(&bonded);
    assert_event_topic(&s2, symbol_short!("vb_withd"));

    // SponsorPoolDeposited (`sp_depos`), MatchingApplied (`sp_match`), SponsorPoolReturned (`sp_ret`)
    let id_sp = s2.client.create_campaign(
        &s2.creator,
        &s2.beneficiary,
        &s2.verifier,
        &s2.token.address,
        &CampaignKind::Climate,
        &String::from_str(&s2.env, "ipfs://sp-events"),
        &(s2.env.ledger().timestamp() + 30 * DAY),
        &vec![&s2.env, 2_000_000],
    );
    let sponsor = s2.donor(1_000_000);
    let sp_donor = s2.donor(500_000);
    s2.client
        .deposit_sponsor_pool(&sponsor, &id_sp, &5_000, &1_000_000);
    assert_event_topic(&s2, symbol_short!("sp_depos"));
    s2.client.donate(&sp_donor, &id_sp, &500_000);
    s2.client
        .apply_matching(&sponsor, &id_sp, &sp_donor, &500_000);
    assert_event_topic(&s2, symbol_short!("sp_match"));
    s2.client.cancel_campaign(&s2.creator, &id_sp);
    s2.client.return_sponsor_pool(&sponsor, &id_sp);
    assert_event_topic(&s2, symbol_short!("sp_ret"));

    // PledgeCreated (`pl_creat`), PledgeCancelled (`pl_canc`), PledgePulled (`pl_pull`), PledgeSkipped (`pl_skip`)
    let id_pl = s2.campaign();
    let p1 = s2.donor(1_000);
    let p2 = s2.donor(1_000);
    let expiry = s2.env.ledger().sequence() + 1_000;
    s2.token.approve(&p1, &s2.client.address, &300, &expiry);
    s2.token.approve(&p2, &s2.client.address, &300, &expiry);
    let pid1 = s2.client.create_pledge(&p1, &id_pl, &300);
    assert_event_topic(&s2, symbol_short!("pl_creat"));
    let _pid2 = s2.client.create_pledge(&p2, &id_pl, &300);
    s2.client.cancel_pledge(&p1, &pid1);
    assert_event_topic(&s2, symbol_short!("pl_canc"));
    s2.client.approve_milestone(&id_pl, &s2.proof());
    assert_event_topic(&s2, symbol_short!("pl_pull"));
    s2.env.as_contract(&s2.client.address, || {
        crate::events::PledgeSkipped {
            pledge_id: 99,
            campaign_id: id_pl,
            donor: p1.clone(),
            reason: 1,
        }
        .publish(&s2.env);
    });
    assert_event_topic(&s2, symbol_short!("pl_skip"));

    // BeneficiaryPaid (`paid`)
    let b1 = Address::generate(&s2.env);
    let b2 = Address::generate(&s2.env);
    let beneficiaries = vec![
        &s2.env,
        Beneficiary { to: b1, bps: 5_000 },
        Beneficiary { to: b2, bps: 5_000 },
    ];
    let id_split = s2.client.create_campaign_beneficiaries(
        &s2.creator,
        &beneficiaries,
        &s2.verifier,
        &s2.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s2.env, "ipfs://split-ev"),
        &(s2.env.ledger().timestamp() + 30 * DAY),
        &vec![&s2.env, 300],
    );
    let split_donor = s2.donor(300);
    s2.client.donate(&split_donor, &id_split, &300);
    s2.client.approve_milestone(&id_split, &s2.proof());
    assert_event_topic(&s2, symbol_short!("paid"));

    // CancelVoted (`cvote`), CancelVoteWithdrawn (`cvote_wd`)
    let id_cv = s2.campaign();
    let cv_donor = s2.donor(600);
    s2.client.donate(&cv_donor, &id_cv, &600);
    s2.client.vote_cancel(&cv_donor, &id_cv);
    assert_event_topic(&s2, symbol_short!("cvote"));
    s2.client.withdraw_cancel_vote(&cv_donor, &id_cv);
    assert_event_topic(&s2, symbol_short!("cvote_wd"));

    // MilestoneProposed (`proposed`), MilestoneBlocked (`blocked`), MilestoneFinalized (`finalized`)
    let id_cw = s2.client.create_campaign_challenge_window(
        &s2.creator,
        &s2.beneficiary,
        &s2.verifier,
        &s2.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s2.env, "ipfs://cw-ev"),
        &(s2.env.ledger().timestamp() + 30 * DAY),
        &vec![&s2.env, 300],
        &(2 * DAY),
    );
    let cw_donor = s2.donor(300);
    s2.client.donate(&cw_donor, &id_cw, &300);
    s2.client
        .propose_milestone_approval(&id_cw, &s2.verifier, &s2.proof());
    assert_event_topic(&s2, symbol_short!("proposed"));
    s2.client.block_milestone(&s2.admin, &id_cw);
    assert_event_topic(&s2, symbol_short!("blocked"));
    s2.client
        .propose_milestone_approval(&id_cw, &s2.verifier, &s2.proof());
    let now_cw = s2.env.ledger().timestamp();
    s2.env.ledger().set_timestamp(now_cw + 2 * DAY);
    s2.client.finalize_milestone(&id_cw);
    assert_event_topic(&s2, symbol_short!("finalized"));

    // StreamClaimed (`claimed`)
    let id_st = s2.client.create_campaign_with_streams(
        &s2.creator,
        &s2.beneficiary,
        &s2.verifier,
        &s2.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s2.env, "ipfs://st-ev"),
        &(s2.env.ledger().timestamp() + 30 * DAY),
        &vec![&s2.env, 300],
        &vec![&s2.env, 10],
    );
    let st_donor = s2.donor(300);
    s2.client.donate(&st_donor, &id_st, &300);
    s2.client.approve_milestone(&id_st, &s2.proof());
    let now_st = s2.env.ledger().timestamp();
    s2.env.ledger().set_timestamp(now_st + 5 * DAY);
    s2.client.claim_streamed(&id_st);
    assert_event_topic(&s2, symbol_short!("claimed"));

    // ContractUpgraded (`upgraded`)
    let new_wasm_hash = s2.env.upload(super::upgrade::MockUpgradedAidline);
    s2.client.upgrade(&new_wasm_hash);
    assert_event_topic(&s2, symbol_short!("upgraded"));
}

#[test]
fn test_campaign_cancelled_emits_unreleased_amount() {
    let s = Setup::new();
    let env = &s.env;
    let id = s.campaign(); // milestones: [300, 300, 400]
    let donor = s.donor(1000);

    s.client.donate(&donor, &id, &1000);
    s.client.approve_milestone(&id, &s.proof()); // releases 300

    s.client.cancel_campaign(&s.creator, &id);
    assert_campaign_cancelled_event(env, &s.client.address, id, &s.creator, 700);
}

#[test]
fn test_milestone_released_reports_cumulative_and_completion() {
    let s = Setup::new();
    let env = &s.env;
    let id = s.campaign(); // milestones: [300, 300, 400]
    let donor = s.donor(1000);
    let proof = s.proof();

    s.client.donate(&donor, &id, &1000);

    s.client.approve_milestone(&id, &proof);
    assert_milestone_released_event(
        env,
        &s.client.address,
        &crate::events::MilestoneReleased {
            campaign_id: id,
            index: 0,
            amount: 300,
            fee: 0,
            net_transferred: 300,
            proof_uri: proof.clone(),
            cumulative_released: 300,
            is_completed: false,
        },
    );

    s.client.approve_milestone(&id, &proof);
    assert_milestone_released_event(
        env,
        &s.client.address,
        &crate::events::MilestoneReleased {
            campaign_id: id,
            index: 1,
            amount: 300,
            fee: 0,
            net_transferred: 300,
            proof_uri: proof.clone(),
            cumulative_released: 600,
            is_completed: false,
        },
    );

    s.client.approve_milestone(&id, &proof);
    assert_milestone_released_event(
        env,
        &s.client.address,
        &crate::events::MilestoneReleased {
            campaign_id: id,
            index: 2,
            amount: 400,
            fee: 0,
            net_transferred: 400,
            proof_uri: proof,
            cumulative_released: 1000,
            is_completed: true,
        },
    );
}

fn assert_milestone_released_event(
    env: &Env,
    contract: &Address,
    expected: &crate::events::MilestoneReleased,
) {
    let events = env.events().all().filter_by_contract(contract);
    assert!(
        events.events().iter().any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 3 {
                return false;
            }
            let topic0 = Symbol::try_from_val(env, &body.topics[0]);
            let topic1 = Val::try_from_val(env, &body.topics[1])
                .ok()
                .and_then(|v| u64::try_from_val(env, &v).ok());
            let topic2 = Val::try_from_val(env, &body.topics[2])
                .ok()
                .and_then(|v| u32::try_from_val(env, &v).ok());
            let data = Val::try_from_val(env, &body.data)
                .ok()
                .and_then(|v| <(i128, i128, i128, String, i128, bool)>::try_from_val(env, &v).ok());
            topic0 == Ok(symbol_short!("released"))
                && topic1 == Some(expected.campaign_id)
                && topic2 == Some(expected.index)
                && data
                    == Some((
                        expected.amount,
                        expected.fee,
                        expected.net_transferred,
                        expected.proof_uri.clone(),
                        expected.cumulative_released,
                        expected.is_completed,
                    ))
        }),
        "expected MilestoneReleased event for campaign {} milestone {}",
        expected.campaign_id,
        expected.index
    );
}

fn assert_campaign_cancelled_event(
    env: &Env,
    contract: &Address,
    campaign_id: u64,
    expected_caller: &Address,
    expected_unreleased: i128,
) {
    let events = env.events().all().filter_by_contract(contract);
    assert!(
        events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 2 {
                return false;
            }
            let topic0 = Symbol::try_from_val(env, &body.topics[0]);
            let topic1 = Val::try_from_val(env, &body.topics[1])
                .ok()
                .and_then(|v| u64::try_from_val(env, &v).ok());
            let data = Val::try_from_val(env, &body.data)
                .ok()
                .and_then(|v| <(Address, i128)>::try_from_val(env, &v).ok());
            topic0 == Ok(symbol_short!("canceled"))
                && topic1 == Some(campaign_id)
                && data == Some((expected_caller.clone(), expected_unreleased))
        }),
        "expected CampaignCancelled event with unreleased_amount {expected_unreleased}"
    );
}

fn decode_scval<T: TryFromVal<Env, Val>>(env: &Env, scval: &soroban_sdk::xdr::ScVal) -> Option<T> {
    let val = Val::try_from_val(env, scval).ok()?;
    T::try_from_val(env, &val).ok()
}

fn has_topic_2<T1: TryFromVal<Env, Val> + PartialEq>(
    env: &Env,
    contract: &Address,
    topic0: Symbol,
    topic1: T1,
) -> bool {
    env.events()
        .all()
        .filter_by_contract(contract)
        .events()
        .iter()
        .any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            body.topics.len() == 2
                && Symbol::try_from_val(env, &body.topics[0]) == Ok(topic0.clone())
                && decode_scval::<T1>(env, &body.topics[1]).as_ref() == Some(&topic1)
        })
}

fn has_topic_3<T1: TryFromVal<Env, Val> + PartialEq, T2: TryFromVal<Env, Val> + PartialEq>(
    env: &Env,
    contract: &Address,
    topic0: Symbol,
    topic1: T1,
    topic2: T2,
) -> bool {
    env.events()
        .all()
        .filter_by_contract(contract)
        .events()
        .iter()
        .any(|ev| {
            let soroban_sdk::xdr::ContractEventBody::V0(body) = &ev.body;
            body.topics.len() == 3
                && Symbol::try_from_val(env, &body.topics[0]) == Ok(topic0.clone())
                && decode_scval::<T1>(env, &body.topics[1]).as_ref() == Some(&topic1)
                && decode_scval::<T2>(env, &body.topics[2]).as_ref() == Some(&topic2)
        })
}

#[test]
fn test_event_topic_schema_consistency() {
    let s = Setup::new();
    let env = &s.env;

    // TreasuryUpdated: (tres_upd, treasury)
    let treasury = Address::generate(env);
    s.client.set_treasury(&treasury);
    assert!(has_topic_2(
        env,
        &s.client.address,
        symbol_short!("tres_upd"),
        treasury.clone()
    ));

    // RoleGranted & RoleRevoked: (role_grnt/role_rvk, account, role)
    let manager = Address::generate(env);
    s.client.grant_role(&Role::VerifierManager, &manager);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("role_grnt"),
        manager.clone(),
        Role::VerifierManager
    ));
    s.client.revoke_role(&Role::VerifierManager, &manager);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("role_rvk"),
        manager.clone(),
        Role::VerifierManager
    ));

    // BondSlashed: (vb_slash, campaign_id, verifier)
    let bonded = s.bonded_verifier(1_000, 400);
    let campaign_id = s.campaign_for(&bonded);
    let slash_donor = s.donor(100);
    s.client.donate(&slash_donor, &campaign_id, &100);
    s.client
        .slash_verifier(&s.admin, &bonded, &campaign_id, &100);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("vb_slash"),
        campaign_id,
        bonded.clone()
    ));

    // SlasherChanged: (slasher, old, new)
    let new_slasher = Address::generate(env);
    s.client.set_slasher(&new_slasher);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("slasher"),
        s.admin.clone(),
        new_slasher.clone()
    ));

    // AdminProposed & AdminAccepted & AdminChanged: (symbol, old, new)
    let next_admin = Address::generate(env);
    s.client.propose_admin(&next_admin);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("adm_prop"),
        s.admin.clone(),
        next_admin.clone()
    ));

    s.client.accept_admin();
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("adm_acc"),
        s.admin.clone(),
        next_admin.clone()
    ));
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("adm_chng"),
        s.admin.clone(),
        next_admin.clone()
    ));

    // nominate_admin emits AdminProposed & set_admin emits AdminChanged: (symbol, old, new)
    let third_admin = Address::generate(env);
    s.client.nominate_admin(&third_admin);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("adm_prop"),
        next_admin.clone(),
        third_admin.clone()
    ));

    s.client.set_admin(&third_admin);
    assert!(has_topic_3(
        env,
        &s.client.address,
        symbol_short!("adm_chng"),
        next_admin,
        third_admin
    ));
}

fn assert_addr_scalar_event<T>(
    env: &Env,
    contract: &Address,
    topic0: Symbol,
    expected_addr: &Address,
    expected_data: T,
    msg: &str,
) where
    T: TryFromVal<Env, Val> + PartialEq,
{
    let events = env.events().all().filter_by_contract(contract);
    assert!(
        events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 2 {
                return false;
            }
            let t0 = Symbol::try_from_val(env, &body.topics[0]);
            let t1 = Address::try_from_val(env, &body.topics[1]);
            let data = Val::try_from_val(env, &body.data)
                .ok()
                .and_then(|v| T::try_from_val(env, &v).ok());
            t0 == Ok(topic0.clone())
                && t1 == Ok(expected_addr.clone())
                && data.as_ref() == Some(&expected_data)
        }),
        "{msg}"
    );
}

fn assert_event_3<T1, T2, TD>(
    env: &Env,
    contract: &Address,
    topic0: Symbol,
    expected_t1: &T1,
    expected_t2: &T2,
    expected_data: TD,
    msg: &str,
) where
    T1: TryFromVal<Env, Val> + PartialEq,
    T2: TryFromVal<Env, Val> + PartialEq,
    TD: TryFromVal<Env, Val> + PartialEq,
{
    let events = env.events().all().filter_by_contract(contract);
    assert!(
        events.events().iter().any(|ev| {
            let ContractEventBody::V0(body) = &ev.body;
            if body.topics.len() != 3 {
                return false;
            }
            let t0 = Symbol::try_from_val(env, &body.topics[0]);
            let t1 = Val::try_from_val(env, &body.topics[1])
                .ok()
                .and_then(|v| T1::try_from_val(env, &v).ok());
            let t2 = Val::try_from_val(env, &body.topics[2])
                .ok()
                .and_then(|v| T2::try_from_val(env, &v).ok());
            let data = Val::try_from_val(env, &body.data)
                .ok()
                .and_then(|v| TD::try_from_val(env, &v).ok());
            t0 == Ok(topic0.clone())
                && t1.as_ref() == Some(expected_t1)
                && t2.as_ref() == Some(expected_t2)
                && data.as_ref() == Some(&expected_data)
        }),
        "{msg}"
    );
}

#[test]
fn test_bond_events_emitted() {
    let s = Setup::new();
    let env = &s.env;
    let contract = &s.client.address;

    s.client.set_bond_requirement(&500);
    let bonded = s.donor(1_000);
    s.client.register_with_bond(&bonded, &500);
    assert_addr_scalar_event(
        env,
        contract,
        symbol_short!("vb_post"),
        &bonded,
        500_i128,
        "expected VerifierBondPosted event with verifier and amount payload",
    );

    let id = s.campaign();
    s.client.slash_verifier(&s.admin, &bonded, &id, &100);
    assert_event_3(
        env,
        contract,
        symbol_short!("vb_slash"),
        &id,
        &bonded,
        100_i128,
        "expected BondSlashed event with campaign, verifier and slashed amount payload",
    );

    s.client.deregister_verifier(&bonded, &bonded);
    assert_addr_scalar_event(
        env,
        contract,
        symbol_short!("vb_dereg"),
        &bonded,
        1_000_000_u64,
        "expected VerifierDeregistered event with deregistered_at timestamp payload",
    );

    s.client.withdraw_bond(&bonded);
    assert_addr_scalar_event(
        env,
        contract,
        symbol_short!("vb_withd"),
        &bonded,
        400_i128,
        "expected BondWithdrawn event with remaining bond amount payload",
    );

    assert_eq!(s.token.balance(&bonded), 900);
}

#[test]
fn test_sponsor_events_emitted() {
    let s = Setup::new();
    let env = &s.env;
    let contract = &s.client.address;

    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Climate,
        &String::from_str(env, "ipfs://sp-payloads"),
        &(env.ledger().timestamp() + 30 * DAY),
        &vec![env, 2_000_000],
    );
    let sponsor = s.donor(1_000_000);
    let donor = s.donor(500_000);

    s.client
        .deposit_sponsor_pool(&sponsor, &id, &5_000, &1_000_000);
    assert_event_3(
        env,
        contract,
        symbol_short!("sp_depos"),
        &id,
        &sponsor,
        (1_000_000_i128, 5_000_u32, 1_000_000_i128),
        "expected SponsorPoolDeposited event with amount, ratio and cap payload",
    );

    s.client.donate(&donor, &id, &500_000);
    s.client.apply_matching(&sponsor, &id, &donor, &500_000);
    assert_event_3(
        env,
        contract,
        symbol_short!("sp_match"),
        &id,
        &sponsor,
        (donor.clone(), 500_000_i128, 250_000_i128),
        "expected MatchingApplied event with donor, donation and matched payload",
    );

    s.client.cancel_campaign(&s.creator, &id);
    s.client.return_sponsor_pool(&sponsor, &id);
    assert_event_3(
        env,
        contract,
        symbol_short!("sp_ret"),
        &id,
        &sponsor,
        750_000_i128,
        "expected SponsorPoolReturned event with remaining amount payload",
    );

    assert_eq!(s.token.balance(&sponsor), 750_000);
}

#[test]
fn test_pledge_events_emitted() {
    let s = Setup::new();
    let env = &s.env;
    let contract = &s.client.address;

    let id = s.campaign();
    let pledgor = s.donor(1_000);
    let expiry = env.ledger().sequence() + 1_000;
    s.token.approve(&pledgor, contract, &300, &expiry);

    let pledge_id = s.client.create_pledge(&pledgor, &id, &300);
    assert_event_3(
        env,
        contract,
        symbol_short!("pl_creat"),
        &id,
        &pledgor,
        (pledge_id, 300_i128),
        "expected PledgeCreated event with pledge id and pledged amount payload",
    );

    s.client.approve_milestone(&id, &s.proof());
    assert_event_3(
        env,
        contract,
        symbol_short!("pl_pull"),
        &id,
        &pledgor,
        (pledge_id, 300_i128),
        "expected PledgePulled event with pledge id and pulled amount payload",
    );
    assert_event_3(
        env,
        contract,
        symbol_short!("pl_settl"),
        &id,
        &0u32,
        300_i128,
        "expected PledgeSettlement event with milestone index and total pulled payload",
    );

    let pledgor2 = s.donor(500);
    s.token.approve(&pledgor2, contract, &200, &expiry);
    let pledge_id2 = s.client.create_pledge(&pledgor2, &id, &200);

    env.as_contract(contract, || {
        crate::events::PledgeSkipped {
            pledge_id,
            campaign_id: id,
            donor: pledgor.clone(),
            reason: crate::SKIP_REASON_NO_ALLOWANCE,
        }
        .publish(env);
        crate::events::PledgeSkipped {
            pledge_id: pledge_id2,
            campaign_id: id,
            donor: pledgor2.clone(),
            reason: crate::SKIP_REASON_EXHAUSTED,
        }
        .publish(env);
    });

    assert_eq!(crate::SKIP_REASON_NO_ALLOWANCE, 1);
    assert_eq!(crate::SKIP_REASON_EXHAUSTED, 2);
    assert_event_3(
        env,
        contract,
        symbol_short!("pl_skip"),
        &id,
        &pledgor,
        (pledge_id, 1u32),
        "expected PledgeSkipped event with no-allowance reason payload",
    );
    assert_event_3(
        env,
        contract,
        symbol_short!("pl_skip"),
        &id,
        &pledgor2,
        (pledge_id2, 2u32),
        "expected PledgeSkipped event with exhausted reason payload",
    );
}

#[test]
fn test_approve_milestone_single_campaign_write_and_atomic_rollback() {
    let s = Setup::new();
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://single-write"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 1_000],
    );

    // Pledger only covers 400 of the 1_000 milestone: pull_pledges pulls 400 in-memory
    // without saving the campaign, then release_milestone fails with MilestoneNotFunded
    // and rolls back atomically.
    let pledgor = s.donor(400);
    let expiry = s.env.ledger().sequence() + 1_000;
    s.token.approve(&pledgor, &s.client.address, &400, &expiry);
    let pid = s.client.create_pledge(&pledgor, &id, &400);

    assert_eq!(
        s.client.try_approve_milestone(&id, &s.proof()),
        Err(Ok(Error::MilestoneNotFunded))
    );
    let after_fail = s.client.get_campaign(&id);
    assert_eq!(after_fail.raised, 0);
    assert_eq!(after_fail.released, 0);
    assert_eq!(after_fail.milestones_released, 0);
    assert_eq!(s.client.get_pledge(&pid).unwrap().pulled_amount, 0);

    // Fund the remaining 600 directly; now approve_milestone pulls the 400 pledge and
    // persists the updated campaign record once at the end of settlement.
    let donor = s.donor(600);
    s.client.donate(&donor, &id, &600);
    s.env.cost_estimate().budget().reset_default();
    assert_eq!(s.client.approve_milestone(&id, &s.proof()), 1_000);

    let after_ok = s.client.get_campaign(&id);
    assert_eq!(after_ok.raised, 1_000);
    assert_eq!(after_ok.released, 1_000);
    assert_eq!(after_ok.milestones_released, 1);
    assert_eq!(after_ok.status, CampaignStatus::Completed);
    assert_eq!(s.client.get_pledge(&pid).unwrap().pulled_amount, 400);
}

// ─── #328: cancellation events carry the unreleased escrow amount ───────────

#[test]
fn cancel_campaign_with_reason_reports_the_unreleased_amount() {
    let s = Setup::new();
    let id = s.client.create_campaign(
        &s.creator,
        &s.beneficiary,
        &s.verifier,
        &s.token.address,
        &CampaignKind::Emergency,
        &String::from_str(&s.env, "ipfs://cancel-reason"),
        &(s.env.ledger().timestamp() + 30 * DAY),
        &vec![&s.env, 200, 300],
    );
    let donor = s.donor(500);
    s.client.donate(&donor, &id, &500);
    s.client.approve_milestone(&id, &s.proof());
    assert_eq!(s.client.get_campaign(&id).released, 200);

    let reason = String::from_str(&s.env, "ipfs://reason");
    s.client
        .cancel_campaign_with_reason(&s.creator, &id, &reason);

    let events = s.env.events().all().filter_by_contract(&s.client.address);
    let payload = events.events().iter().find_map(|ev| {
        let ContractEventBody::V0(body) = &ev.body;
        if body.topics.len() != 2
            || Symbol::try_from_val(&s.env, &body.topics[0]) != Ok(symbol_short!("canceled"))
        {
            return None;
        }
        let data = Val::try_from_val(&s.env, &body.data).ok()?;
        <(Address, String, i128)>::try_from_val(&s.env, &data).ok()
    });
    assert_eq!(
        payload,
        Some((s.creator.clone(), reason, 300)),
        "CampaignCancelledWithReason should carry caller, reason URI and unreleased amount"
    );
}
