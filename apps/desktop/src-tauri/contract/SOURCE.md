# Asset contract schema

`asset-contract.schema.json` is a byte copy of the Dungeon Game asset contract's JSON Schema.
Don't edit it. Change the contract in dungeon-game first, then re-copy it with
`scripts/sync-asset-contract.sh <dungeon-game checkout> <commit>`, which also rewrites this file.
`export::contract`'s tests fail when the copy's sha256 differs from the one below, or when the
schema's manifest `contractVersion` differs from `CONTRACT_VERSION`.

- Repository: `ramiro314/dungeon-game`
- Path: `docs/asset-contract.schema.json`
- Commit: `c0918df00b58f85df47a3440796750ee4cceeff9`
- sha256: `f415b582719351e7c94029cb1ec98bed68ada0a45cb41497445036d4d52014b7`
