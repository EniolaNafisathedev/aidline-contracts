# Deployment

How to build and deploy the Aidline contract. Everything here targets **testnet**. Do not deploy to mainnet before an external audit. See [THREAT_MODEL.md](THREAT_MODEL.md).

## Prerequisites

- Rust, pinned to the version in [`rust-toolchain.toml`](../rust-toolchain.toml) (rustup installs it automatically), with the `wasm32v1-none` target: `rustup target add wasm32v1-none`
- The [Stellar CLI](https://developers.stellar.org/docs/tools/cli) v28.1.0 or newer (CI uses version 28.1.0)
- A funded testnet identity:

  ```sh
  stellar keys generate deployer --network testnet --fund
  ```

## Build and test

```sh
make fmt     # format
make lint    # clippy with warnings as errors
make test    # unit tests
make build   # builds target/wasm32v1-none/release/aidline.wasm
```

These are the same checks CI runs.

## Verify a build (WASM hash)

Mainnet needs a recorded WASM hash, and a reviewer needs a way to check that a build matches it.

```sh
make hash      # sha256 of the WASM `make build` produced, the same value CI records
make wasm-hash # reproducible build plus hash report for a release note
```

`make wasm-hash` prints a report you can paste into a release note:

```text
wasm:    aidline.optimized.wasm
sha256:  <64 hex characters>
size:    <bytes> bytes
rustc:   rustc <version> (<commit> <date>)
cargo:   cargo <version> (<commit> <date>)
stellar: stellar <version> (<commit>)
```

The script builds with `--locked` into a fresh target directory, with incremental compilation off, a fixed `SOURCE_DATE_EPOCH` and the checkout and cargo paths remapped, then runs `stellar contract optimize`. The hash is for the optimized file, not the raw `cargo build` output that `make build` leaves in `target/`.

**What has to match.** The hash only reproduces on the same `rustc`, `cargo` and Stellar CLI versions, and from the same `Cargo.lock`. CI and local builds both use the toolchain pinned in `rust-toolchain.toml` and Stellar CLI 28.1.0, so record the `rustc` and `stellar` lines from the report next to the hash in every release note, and install exactly those versions to verify it.

**Verifying a release.**

1. Check out the release tag.
2. Install the `rustc` and Stellar CLI versions from the release note.
3. Run `./scripts/wasm-hash.sh --verify <sha256 from the release note>`. It exits non-zero and prints both hashes if they differ.
4. Compare the hash with the one in the contract's deployed wasm (`stellar contract info`, or the hash used in `upgrade`) before trusting a deployment.

`./scripts/wasm-hash.sh --twice` builds twice from clean target directories and fails if the two hashes differ. Run it after changing the toolchain or the build profile.

## Deploy to testnet

```sh
./scripts/deploy-testnet.sh deployer
```

The script:

1. Checks its prerequisites before touching the network: the `stellar` CLI is in `PATH`, the identity exists in the keystore, testnet is reachable, and the identity holds testnet XLM (it offers to fund the identity with friendbot if the balance is empty).
2. Builds the contract and verifies that `target/wasm32v1-none/release/aidline.wasm` was produced.
3. Deploys it with the identity as **admin** and native XLM as the token. Pass a token contract id as the second argument to use another token.
4. Registers the admin as the first verifier so you can test the whole flow.
5. Writes the result to `.env.testnet` and checks that every entry in it is well formed.

Each step fails with a message that names the command to run next instead of an opaque network error.

`.env.testnet` looks like this:

```
AIDLINE_CONTRACT_ID=C...
AIDLINE_TOKEN_ID=C...
AIDLINE_ADMIN=G...
AIDLINE_NETWORK=testnet
```

Copy `AIDLINE_CONTRACT_ID` and `AIDLINE_TOKEN_ID` into the [backend](https://github.com/aidline-org/aidline-backend) `.env` and the [frontend](https://github.com/aidline-org/aidline-frontend) `.env.local`. The backend should also get `INDEXER_START_LEDGER` set to the deployment ledger.

## TypeScript bindings

The [frontend](https://github.com/aidline-org/aidline-frontend) and [backend](https://github.com/aidline-org/aidline-backend) consume typed Soroban contract bindings generated from `aidline.wasm` rather than hand-coding contract method signatures or error enums.

### Generating locally

Run `make bindings` (which builds the WASM first and writes the generated TypeScript package to `packages/aidline-bindings`):

```sh
make bindings
cd packages/aidline-bindings
npm install
npm run build
```

### Consuming in frontend and backend

1. **From CI artifacts:** Every pull request and push to `main` runs `stellar contract bindings typescript` in `.github/workflows/ci.yml` and uploads the `aidline-typescript-bindings` artifact. Download and unpack it into your app's workspace or local dependency path.
2. **From a local checkout:** Reference the built `packages/aidline-bindings` directory as a local dependency (for example `"aidline-bindings": "file:../aidline-contracts/packages/aidline-bindings"` in `package.json`).
3. **Instantiate the client:** Pass the deployed `AIDLINE_CONTRACT_ID`, Stellar network passphrase, and Soroban RPC URL:

   ```ts
   import { Client } from 'aidline-bindings';

   export const aidlineClient = new Client({
     contractId: process.env.AIDLINE_CONTRACT_ID!,
     networkPassphrase: 'Test SDF Network ; September 2015',
     rpcUrl: process.env.SOROBAN_RPC_URL ?? 'https://soroban-testnet.stellar.org',
   });
   ```

Re-run `make bindings` (or pull the updated CI artifact) after every contract interface or error-enum change so downstream TypeScript types stay aligned with the deployed WASM.

## Testnet smoke test

After deploying to testnet, run the end-to-end smoke test script to verify that the deployed contract works correctly on-chain:

```sh
./scripts/smoke-test-testnet.sh <contract_id> <creator_identity> <beneficiary_identity> <verifier_identity> <donor_identity> [token_contract_id]
```

Or pass identities and the contract id via environment variables:

```sh
export AIDLINE_CONTRACT_ID="CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK"
export AIDLINE_CREATOR="creator"
export AIDLINE_BENEFICIARY="beneficiary"
export AIDLINE_VERIFIER="verifier"
export AIDLINE_DONOR="donor"

./scripts/smoke-test-testnet.sh
```

The script exercises the core contract lifecycle using the Stellar CLI:
1. **Creates a campaign** with two milestones.
2. **Donates tokens** into escrow.
3. **Approves the first milestone** as verifier, releasing payout to the beneficiary.
4. **Cancels the campaign** as creator.
5. **Claims a pro-rata refund** for the donor.

The script prints the outcome of each step, outputs `=== TESTNET SMOKE TEST PASSED ===` upon completion, and exits non-zero on any failure.

## Current testnet deployment

|          |                                                                                                                             |
| -------- | --------------------------------------------------------------------------------------------------------------------------- |
| Contract | `CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK`                                                                  |
| Token    | Native XLM (`CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`)                                                     |
| Explorer | [stellar.expert](https://stellar.expert/explorer/testnet/contract/CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK) |

## Try it from the command line

The examples below cover the core contract flows and can be pasted into a terminal as they are. [CLI.md](CLI.md) is the complete reference: it documents every public contract entry point, including every read-only view.

### Argument formatting

- **Addresses** are `G...` strkeys. Resolve a keystore identity to its address with `$(stellar keys address <identity>)`.
- **Strings** (`metadata_uri`, `proof_uri`) are quoted UTF-8 and are limited to 256 bytes, for example `--proof_uri "ipfs://bafy..."`.
- **Vectors** are JSON arrays written in single quotes: `--milestones '[5000000000, 5000000000]'`, `--milestone_due_dates '[1751328000, 1767225600]'`.
- **Enums** use the variant name, not a number: `--kind Emergency` or `--kind Climate`.
- **Amounts** are integers in the token's smallest unit (stroops): `1 XLM = 10000000`, so `100 XLM = 1000000000`.

### Setup

```sh
export AIDLINE_CONTRACT_ID=CALNXTTPKPTCCWSTN3NHQNZHPXM2IXQZQMFBCCK7LI3N5FRB6DB5NLHK  # from .env.testnet
export NATIVE_XLM_ID=CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC
export NETWORK=testnet
```

The identity names used below (`creator`, `beneficiary1`, `verifier1`, `donor1`, `sponsor1`) are keystore identities, created and funded once with:

```sh
stellar keys generate creator --network testnet --fund
```

### Create a campaign

`create_campaign(creator, beneficiary, verifier, token, kind, metadata_uri, deadline, milestones)` opens a campaign and returns its id. The goal is the sum of `milestones`.

```sh
# Emergency campaign
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source creator --network $NETWORK \
  -- create_campaign \
  --creator $(stellar keys address creator) \
  --beneficiary $(stellar keys address beneficiary1) \
  --verifier $(stellar keys address verifier1) \
  --token $NATIVE_XLM_ID \
  --kind Emergency \
  --metadata_uri "ipfs://bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi" \
  --deadline 1767225600 \
  --milestones '[5000000000, 5000000000]'

# Climate campaign: identical, only --kind changes
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source creator --network $NETWORK \
  -- create_campaign \
  --creator $(stellar keys address creator) \
  --beneficiary $(stellar keys address beneficiary1) \
  --verifier $(stellar keys address verifier1) \
  --token $NATIVE_XLM_ID \
  --kind Climate \
  --metadata_uri "ipfs://bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi" \
  --deadline 1767225600 \
  --milestones '[5000000000, 5000000000]'
```

`Emergency` campaigns may additionally use `emergency_fast_track`; `Climate` campaigns may not.

### Donate, approve, cancel, refund

```sh
# Donate 100 XLM into campaign 0; returns the accepted amount
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source donor1 --network $NETWORK \
  -- donate \
  --donor $(stellar keys address donor1) \
  --campaign_id 0 \
  --amount 1000000000

# The campaign verifier approves milestone 0 with a proof link and releases the payout
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source verifier1 --network $NETWORK \
  -- approve_milestone \
  --campaign_id 0 \
  --proof_uri "ipfs://bafybeic7proofofcompletionforfirstmilestoneexampleuri"

# Creator (or admin) cancels the campaign, which opens refunds
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source creator --network $NETWORK \
  -- cancel_campaign \
  --caller $(stellar keys address creator) \
  --campaign_id 0

# Donor claims a pro rata share of whatever was never released
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source donor1 --network $NETWORK \
  -- refund \
  --donor $(stellar keys address donor1) \
  --campaign_id 0
```

### Verifier bonds

```sh
# Register as a verifier by posting a 100 XLM bond
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source verifier1 --network $NETWORK \
  -- register_with_bond \
  --verifier $(stellar keys address verifier1) \
  --bond_amount 1000000000

# After deregister_verifier and the withdraw delay, take the bond back
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source verifier1 --network $NETWORK \
  -- withdraw_bond \
  --verifier $(stellar keys address verifier1)

# Admin (or Slasher) slashes 50 XLM of the bond into campaign 0's escrow
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source deployer --network $NETWORK \
  -- slash_verifier \
  --caller $(stellar keys address deployer) \
  --verifier $(stellar keys address verifier1) \
  --campaign_id 0 \
  --slash_amount 500000000
```

### Sponsor matching pools and pledges

```sh
# Sponsor opens a 50% matching pool capped at 200 XLM
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source sponsor1 --network $NETWORK \
  -- deposit_sponsor_pool \
  --sponsor $(stellar keys address sponsor1) \
  --campaign_id 0 \
  --ratio_bps 5000 \
  --amount 2000000000

# Anyone applies the pool against a donation while the campaign is active
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source sponsor1 --network $NETWORK \
  -- apply_matching \
  --sponsor $(stellar keys address sponsor1) \
  --campaign_id 0 \
  --donor $(stellar keys address donor1) \
  --donation_amount 1000000000

# Sponsor reclaims what was never matched, once the campaign is no longer active
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source sponsor1 --network $NETWORK \
  -- return_sponsor_pool \
  --sponsor $(stellar keys address sponsor1) \
  --campaign_id 0

# Donor pledges up to 200 XLM; grant the token allowance first (see ARCHITECTURE.md)
stellar contract invoke --id $AIDLINE_CONTRACT_ID --source donor1 --network $NETWORK \
  -- create_pledge \
  --donor $(stellar keys address donor1) \
  --campaign_id 0 \
  --pledged_amount 2000000000
```

### Read-only views

Read-only views simulate locally and do not submit a transaction.

```sh
# Is an address a verifier?
stellar contract invoke --id $AIDLINE_CONTRACT_ID --network testnet --source deployer \
  -- is_verifier --who $(stellar keys address deployer)

# How many campaigns exist?
stellar contract invoke --id $AIDLINE_CONTRACT_ID --network testnet --source deployer \
  -- campaign_count
```

## Upgrading a deployed contract

The contract keeps a storage schema version in instance storage. `schema_version()` reports it, and a build only runs against data at its own `SCHEMA_VERSION`.

1. Build and test the new wasm, and check whether `SCHEMA_VERSION` changed.
2. Upload the wasm and call `upgrade(new_wasm_hash)` as the admin.
3. Call `schema_version()`. If it is lower than the new build's `SCHEMA_VERSION` (a deployment from before versioning reports `0`), the state-changing entry points (`create_*campaign*`, `donate`, `approve_milestone*`, `emergency_fast_track`, `refund*`, `deposit_sponsor_pool`, `apply_matching`, `create_pledge`, `register_with_bond`) fail with `MigrationPending` (49) until step 4 is done. Reads keep working.
4. Call `migrate()` as the admin. It upgrades the data one version at a time, returns the new version and publishes a `migrated` event with `(from, to)`.
5. `migrate()` can be called again safely; with nothing pending it changes nothing.

When you change a stored struct, raise `SCHEMA_VERSION` and add the step for the old version to the `match` in `migrate`.

## Keys and secrets

- The deployer identity becomes the admin. Treat its key as the most sensitive thing in the project.
- Never commit secret keys. `.env.testnet` holds only public values.
- For mainnet, use a hardware wallet or a multisig account as admin.

### Handing over admin

Use the two-step flow for every handover: the current admin calls `propose_admin(new_admin)`, then `new_admin` calls `accept_admin()` from the address it will control. Single-step `set_admin(new_admin)` stays for compatibility but rejects the contract address and cannot prove the incoming key works, so a mistyped address loses admin control permanently (#332).

## Checklist before a mainnet deploy

- [ ] External audit completed and findings resolved
- [ ] Open items in [THREAT_MODEL.md](THREAT_MODEL.md) closed or accepted in writing
- [ ] Admin is a multisig, not a single key
- [ ] Token contract verified (native XLM or a well known issuer)
- [ ] Resource costs regenerated (see [ARCHITECTURE.md](ARCHITECTURE.md))
- [ ] Deployed WASM hash recorded and matches a tagged release
- [ ] Backend and frontend point at the new contract id
