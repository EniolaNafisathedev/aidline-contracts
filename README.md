<p align="center">
  <img src="https://raw.githubusercontent.com/aidline-org/aidline-frontend/main/public/brand/aidline-wordmark.png" alt="Aidline" width="420">
</p>

# Aidline Contracts

[![CI](https://github.com/aidline-org/aidline-contracts/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aidline-org/aidline-contracts/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Live demo:** [aidline-frontend.vercel.app](https://aidline-frontend.vercel.app) · **API:** [aidline-api.onrender.com](https://aidline-api.onrender.com/stats) · Stellar testnet

Soroban smart contracts for **Aidline**, where diaspora communities fund disaster relief and climate work back home, with proof it landed.

When a flood hits home or a reforestation project needs funding, people abroad are often the first to give, and they usually have no idea where their money ends up. Aidline fixes that by holding donations in an on chain escrow and releasing them to the people doing the work one milestone at a time, only after an independent verifier confirms each milestone was delivered. If a campaign stalls, donors get their unreleased money back.

This repo is one of three:

| Repo | What it does |
| --- | --- |
| [aidline-contracts](https://github.com/aidline-org/aidline-contracts) | Escrow, milestones, verifiers and refunds (this repo) |
| [aidline-backend](https://github.com/aidline-org/aidline-backend) | Indexes contract events, stores campaign metadata and proofs, verifier registry API |
| [aidline-frontend](https://github.com/aidline-org/aidline-frontend) | Web app for donors, campaign creators and verifiers |

## How it works

```
 donor ──donate──▶ ┌──────────────────────┐
 donor ──donate──▶ │   Aidline escrow     │ ──milestone 1──▶ beneficiary
 donor ──donate──▶ │  (funds held here)   │ ──milestone 2──▶ beneficiary
                   └──────────┬───────────┘ ──milestone 3──▶ beneficiary
                              │                    ▲
                   cancelled or expired?           │ approves with proof
                              │                 verifier
                              ▼
                   donors claim pro rata refunds
```

1. The **admin** registers trusted **verifiers** (NGOs, auditors, local partners).
2. A **creator** opens a campaign: type (`Emergency` or `Climate`), beneficiary, verifier, deadline and a list of milestone amounts. The goal is the sum of the milestones.
3. **Donors** give in the campaign token (for example USDC). Funds stay in the contract.
4. The **verifier** reviews evidence and calls `approve_milestone` with a link to the proof. The next milestone is paid to the beneficiary.
5. When every milestone is paid, the campaign is `Completed`.
6. If the campaign is cancelled or passes its deadline first, each donor can call `refund` to get back their share of whatever was never released.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for storage layout, events, and design decisions. More documentation:

- [Threat model](docs/THREAT_MODEL.md): what each role can and cannot do, and which risks are still open
- [Deployment](docs/DEPLOYMENT.md): build, deploy to testnet, mainnet checklist
- [CLI guide](docs/CLI.md): copy-and-paste Stellar CLI examples for every contract function
- [Error code reference](docs/ERRORS.md): complete numeric error codes, returning functions, and caller remedies
- [Glossary](docs/GLOSSARY.md): definitions of contract domain terms (escrow, milestones, verifier bonds, pledges, etc.)
- [Decision records](docs/adr/README.md): why the contract is built the way it is
- [Roadmap](ROADMAP.md)

## Contract interface

Every public entry point, grouped by area. [`contracts/aidline/src/lib.rs`](contracts/aidline/src/lib.rs) holds the exact signature of each one.

| Function | Who can call | Description |
| --- | --- | --- |
| `__constructor(admin, token)` | deployer | Sets the admin and the token all campaigns raise in |
| `grant_role(role, account)`, `revoke_role(role, account)`, `has_role(role, account)` | admin (grant/revoke), anyone (has_role) | Delegates and queries the `VerifierManager` and `Slasher` roles |
| `set_admin(new_admin)` | admin | Single-step handover kept for compatibility; rejects the contract address. Prefer `propose_admin` + `accept_admin` |
| `nominate_admin(candidate)`, `propose_admin(new_admin)`, `accept_admin()` | admin, then the candidate | Two step admin handover; `pending_admin()` reports the candidate |
| `pause()`, `unpause()` | admin | Stops and restarts the state changing entry points |
| `upgrade(new_wasm_hash)` | admin | Replaces the deployed WASM |
| `schema_version()`, `migrate()` | anyone (read), admin (migrate) | Reports and upgrades the storage schema |
| `set_platform_fee(fee_bps)`, `set_treasury(treasury)`, `sweep_dust(to)` | admin | Platform fee, treasury and dust left over after refunds |
| `add_allowed_token(token)`, `remove_allowed_token(token)`, `is_token_allowed(token)` | admin (change), anyone (read) | Token allowlist used when a campaign is created |
| `queue_action(action)`, `cancel_action(action_id)`, `execute_action(action_id)`, `queued_action(action_id)` | admin or slasher (queue), admin (cancel), anyone (execute after the delay) | Two day timelock around reassignment, slashing, bond rules, upgrades, and platform fee, treasury and slasher changes |
| `add_verifier(caller, verifier)`, `remove_verifier(caller, verifier)` | admin or VerifierManager | Registers or unregisters a verifier without a bond; rejects a verifier whose bond is still pending withdrawal |
| `deregister_verifier(caller, verifier)` | verifier, admin or VerifierManager | Starts the bond withdrawal for a verifier |
| `set_verifier_profile(verifier, profile_uri)` | admin | Sets a verifier's public profile URI |
| `set_bond_requirement(amount)`, `set_bond_withdraw_delay(delay)` | admin | The bond every verifier must post and how long they wait to withdraw it |
| `register_with_bond(verifier, bond_amount)` | anyone | Registers as a verifier by posting at least the required bond |
| `withdraw_bond(verifier)` | verifier | Returns the bond after the delay, once no campaigns are still active and the verifier is no longer registered |
| `slash_verifier(caller, verifier, campaign_id, slash_amount)` | the slasher (the admin until `set_slasher` says otherwise) | Slashes a bond into that campaign's escrow for its donors |
| `set_slasher(slasher)` | admin | Names the address allowed to slash |
| `reassign_verifier(campaign_id, new_verifier)` | admin | Moves a live campaign to another verifier (at most 2 per campaign) |
| `create_campaign(creator, beneficiary, verifier, token, kind, metadata_uri, deadline, milestones)` | anyone | Opens a campaign and returns its id |
| `create_campaign_min_donation(..., min_donation)`, `create_campaign_with_cooldown(..., approval_cooldown)`, `create_campaign_with_due_dates(..., milestone_due_dates)`, `create_campaign_beneficiaries(creator, beneficiaries, ...)`, `create_campaign_with_stretch(..., stretch_milestones)`, `create_campaign_challenge_window(..., challenge_window)`, `create_campaign_with_streams(..., stream_days)` | anyone | The same arguments as `create_campaign` plus a minimum donation floor, an approval cooldown, per milestone due dates, split beneficiaries, stretch milestones, a challenge window or a stream schedule |
| `create_multisig_campaign(creator, beneficiary, verifiers, threshold, token, kind, metadata_uri, deadline, milestones)` | anyone | Opens a campaign that needs `threshold` of its `verifiers` to approve each milestone |
| `donate(donor, campaign_id, amount)` | anyone | Sends tokens into escrow, up to the remaining goal |
| `deposit_sponsor_pool(sponsor, campaign_id, ratio_bps, amount)` | sponsor | Creates or tops up a matching pool |
| `apply_matching(sponsor, campaign_id, donor, donation_amount)` | anyone | Matches a donation from the pool while the campaign is active |
| `return_sponsor_pool(sponsor, campaign_id)` | sponsor | Returns whatever the pool never matched |
| `create_pledge(donor, campaign_id, pledged_amount)` | donor | Records a pledge backed by a token allowance |
| `cancel_pledge(donor, pledge_id)` | donor | Drops a pledge that has not been pulled yet |
| `approve_milestone(campaign_id, proof_uri)` | campaign verifier | Releases the next milestone to the beneficiary |
| `approve_milestone_multisig(campaign_id, verifier, proof_uri)` | any listed verifier | Records one vote towards the multisig threshold |
| `reject_milestone(campaign_id, reason, details_uri)` | campaign verifier | Rejects the milestone instead of releasing it |
| `propose_milestone_approval(campaign_id, verifier, proof_uri)` | campaign verifier | Starts a challenge window instead of paying immediately |
| `finalize_milestone(campaign_id)` | anyone | Pays a proposal out once its challenge window has passed |
| `block_milestone(caller, campaign_id)` | admin or donors | Blocks a proposal during its challenge window |
| `emergency_fast_track(campaign_id)` | campaign verifier | Releases the capped advance on an `Emergency` campaign |
| `claim_streamed(campaign_id)` | beneficiary | Claims the payout streamed so far |
| `cancel_campaign(caller, campaign_id)`, `cancel_campaign_with_reason(caller, campaign_id, reason_uri)` | creator or admin | Stops the campaign and opens refunds |
| `archive_campaign(campaign_id)` | anyone | Deletes the state of a finished campaign once everything is paid out |
| `refund(donor, campaign_id)` | donor | Claims a pro rata share of what was never released |
| `refund_for(donor, campaign_id)` | anyone | Pushes that refund to the donor; the tokens never go to the caller |
| `rollover_refund(donor, from_campaign, to_campaign)` | donor | Moves a refund into another campaign instead of withdrawing it |
| `vote_cancel(donor, campaign_id)`, `withdraw_cancel_vote(donor, campaign_id)` | donor | Votes to cancel a stalled campaign, or takes the vote back |
| `execute_vote_cancel(campaign_id)`, `cancel_vote_weight(campaign_id)` | anyone | Applies the votes once the threshold and the stall period are met |
| `update_metadata(campaign_id, new_metadata_uri)` | creator | Replaces the campaign's metadata URI |
| `extend_deadline(campaign_id, new_deadline)`, `extend_deadline_by(campaign_id, additional_seconds)` | creator | The one time deadline extension |
| `get_campaign(campaign_id)`, `get_campaign_status(campaign_id)`, `effective_status(campaign_id)`, `campaign_count()` | anyone | Campaign record, stored status, status including expiry, total count |
| `remaining_to_goal(campaign_id)`, `get_campaign_headroom(campaign_id)`, `next_milestone(campaign_id)`, `get_campaign_milestones(campaign_id)`, `stretch_milestone_count(campaign_id)` | anyone | Funding progress and the milestone schedule |
| `is_refundable(campaign_id)`, `refundable_amount(campaign_id, donor)`, `is_refundable_for(campaign_id, donor)`, `contribution_of(campaign_id, donor)`, `donors(campaign_id, start, limit)`, `get_beneficiaries(campaign_id)` | anyone | Refund state and who gave what; donors are paginated, 50 per page |
| `is_verifier(who)`, `verifier_profile(verifier)`, `verifier_stats(verifier)`, `get_verifier_campaign_count(verifier)`, `verifier_reassignments(campaign_id)` | anyone | Verifier registry and track record |
| `get_verifier_bond(verifier)`, `get_historical_verifier_bond(verifier, nonce)`, `get_verifier_bond_nonce(verifier)`, `bond_requirement()`, `bond_withdraw_delay()`, `total_bonded()`, `total_obligations(token)`, `get_slasher()`, `slashed_recovery(campaign_id)` | anyone | Bond, slasher and slashing state |
| `get_sponsor_pool(campaign_id, sponsor)`, `get_sponsor_pools_for_campaign(campaign_id)`, `get_pledge(pledge_id)`, `get_active_pledges_for_campaign(campaign_id)` | anyone | Sponsor pools and pledges |
| `milestone_due_dates(campaign_id)`, `get_milestone_due_date(campaign_id, index)`, `is_milestone_overdue(campaign_id)`, `challenge_window(campaign_id)`, `pending_approval(campaign_id)`, `get_milestone_approvals(campaign_id, milestone_index)`, `get_milestone_approval_proofs(campaign_id, milestone_index)`, `approval_cooldown(campaign_id)`, `last_approval_time(campaign_id)` | anyone | Due dates, the challenge window and the approval history |
| `bump_campaign_ttl(campaign_id)`, `extend_campaign_ttl(campaign_id)` | anyone | Keeps the storage of a long running campaign alive |
| `admin()`, `pending_admin()`, `token()`, `version()`, `is_paused()`, `platform_fee()`, `treasury()` | anyone | Contract wide settings, including `version`, the semantic version string from `Cargo.toml` |

Error codes are documented in the [Error Code Reference](docs/ERRORS.md) and defined in [`errors.rs`](contracts/aidline/src/errors.rs).

## Getting started

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install), pinned to the version in [`rust-toolchain.toml`](rust-toolchain.toml), with the `wasm32v1-none` target
  ```sh
  rustup target add wasm32v1-none
  ```
- [Stellar CLI](https://developers.stellar.org/docs/tools/cli/install-cli) v28.1.0 or newer
  ```sh
  cargo install --locked stellar-cli --version 28.1.0
  ```

### Build and test

```sh
make test     # run unit tests
make build    # build the optimized WASM with stellar contract build
make fmt      # format
make lint     # clippy with warnings as errors
make bindings # generate TypeScript bindings package
```

### TypeScript bindings

Both `aidline-frontend` and `aidline-backend` consume typed contract bindings generated directly from the compiled Soroban WASM so method signatures, structs, and error codes stay in sync with the contract:

```sh
# Build the contract WASM and generate bindings into packages/aidline-bindings
make bindings

# Build the npm package
cd packages/aidline-bindings
npm install
npm run build
```

You can link or install the generated package locally (`file:../aidline-contracts/packages/aidline-bindings`) or download the `aidline-typescript-bindings` artifact from CI, then initialize the client in TypeScript:

```ts
import { Client } from 'aidline-bindings';

const client = new Client({
  contractId: 'CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK',
  networkPassphrase: 'Test SDF Network ; September 2015',
  rpcUrl: 'https://soroban-testnet.stellar.org',
});
```

CI verifies TypeScript bindings generation and uploads the latest `aidline-typescript-bindings` workflow artifact on every pull request and push to `main`. See [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md#typescript-bindings) for full integration details.

### Deploy to testnet

```sh
# one time: create and fund a testnet identity
stellar keys generate alice --network testnet --fund

# deploy (uses native XLM as the campaign token by default)
./scripts/deploy-testnet.sh alice
```

The script prints the contract id and writes the ids to `.env.testnet`. Copy them into the backend and frontend `.env` files.

### Current testnet deployment

| | |
| --- | --- |
| Contract | [`CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK`](https://stellar.expert/explorer/testnet/contract/CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK) |
| Token | Native XLM (`CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`) |

## Project layout

```
contracts/aidline/src/
  lib.rs       contract entry points
  types.rs     Campaign, CampaignKind, CampaignStatus, storage keys
  storage.rs   storage helpers and TTL management
  events.rs    events emitted for indexers
  errors.rs    contract error codes
  test/        unit tests, one module per area
docs/          architecture and design notes
scripts/       deployment helpers
```

## Contributing

We welcome contributions of every size, from typo fixes to new contract features. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and look for issues labelled `good first issue`.

Browse open work by complexity in [ISSUES.md](ISSUES.md), including good first issues for newcomers.

## Security

This code has not been audited yet. Please do not use it with real funds on mainnet. If you find a vulnerability, follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## License

[MIT](LICENSE)
