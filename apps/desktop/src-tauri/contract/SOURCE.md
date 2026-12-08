# Asset contract schema

`asset-contract.schema.json` is a byte copy of the Dungeon Game asset contract's JSON Schema.
Don't edit it. Change the contract in dungeon-game first, then re-copy it with
`scripts/sync-asset-contract.sh <dungeon-game checkout> <commit>`, which also rewrites this file.
`export::contract`'s tests fail when the copy's sha256 differs from the one below, or when the
schema's manifest `contractVersion` differs from `CONTRACT_VERSION`.

- Repository: `ramiro314/dungeon-game`
- Path: `docs/asset-contract.schema.json`
- Commit: `ae46e0c3edfb9b18ad91919350d46f7f21273dc2`
- sha256: `eaeca88fa397a89d9a910b9fc114ed5fb1f3f949b4b820f10ad58605429f5d0e`
