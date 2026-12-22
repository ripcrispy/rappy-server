# newserv compatibility notes

newserv @ `e37f12ab`. MIT. Citations are to `README.md` sections and `src/` files.

## Cross-version policy (README "Cross-version play")
- All versions see and interact in lobbies. Default game groups: V1+V2, GC+Xbox (`CompatibilityGroups` in config).
- Fixed restrictions regardless of config: DC v1 cannot join v2 games unless allowed by the creator; DC v1 barred
  from Ultimate/Battle/Challenge; Episode II = GC/Xbox/BB only; Episode IV = BB only; Episode III isolated.
- Cross-major-version items are explicitly flagged as untested/buggy.
- Server drop modes use the **leader's** version tables; BB leader + `client` mode falls back to `shared`.

## Drop modes (README "Item tables and drop modes")
`disabled`, `client` (leader generates; retail default for non-BB), `shared`, `private`, `duplicate`.
Relevance: `client` mode means non-BB servers do not author drops — server authority is limited (see
`OPEN_QUESTIONS_AND_RISKS.md`).

## Server-side saves (README "Server-side saves")
GC Plus: inventory/character are *save only* unless client functions are enabled. Implication: rappy-server cannot
restore a GC Plus character to the client without client-side code execution, which Sylverant says Plus rejects
(0xB2 → disconnect, SYL-L `handle_gclogine` comment). Conflict recorded as Q6.

## Version identifiers
README "Memory patches" table: GC Plus US = `3OE2` (v1.2 in newserv numbering = disc `DOL-GPOE-0-02`), JP Plus
`3OJ4`/`3OJ5`. Rappy targets `GPOE8P` USA v1.02 = the same US Plus build.

## Connection notes (README "How to connect")
- Real GC: point DNS + gateway at the server; DNS on UDP 53.
- **GC Plus / Ep3 refuse servers on the same subnet** as the console → port-forward + external address, or a second
  interface. Rappy (native) may not reproduce this check — irrelevant to the server but relevant to test setup.
- Dolphin HLE BBA: PSO rejects DNS answers from the same IP; use tapserver BBA (`127.0.0.1:5059`) for same-host tests.

## Quests (README "Installing quests")
`q###-VERSION-LANG.{bin,dat}`; versions `d1, dc, pc, gc, gc3, xb, bb`; many encodings (PRS-compressed default,
`.qst`, `.gci`, `.dlq`, `.vms`). See `CONTENT_FORMAT_CATALOG.md`.

## Useful implementation references (behaviour only; MIT allows reuse with notice)
`src/CommandFormats.hh` (best single command catalogue), `src/PSOEncryption.cc`, `src/Compression.cc` (PRS),
`src/DNSServer.cc`, `src/PatchFileIndex.cc`, `src/Quest.cc`, `src/ItemCreator.cc`.
