# Content format catalogue (survey level)

Depth: names, owners and where each format is documented. Parsers come in Phase 7.

| Format | Used for | Versions | Reference implementations | Status |
|---|---|---|---|---|
| PRS | LZ77-family compression for quests, archives, many game files | all | pso_tools `prstool/prs-{comp,decomp}.c` (AGPL header), NS `src/Compression.cc` (MIT) | reference |
| Quest `.bin` / `.dat` | quest script / map objects, PRS-compressed | per version (`d1 dc pc gc xb bb`) | NS `src/Quest.cc`, `QuestScript.cc`; pso_tools `qst_tool` | reference |
| `.qst` | online/download quest container (0x44/0x13 or 0xA6/0xA7 chunks) | DC/PC/GC/BB | NS (decode-qst), pso_tools `qst_tool` | reference |
| `.gci` / `.dlq` / `.vms` | memory-card / download-quest encodings (some encrypted with serial seed) | GC / DC | NS decode-gci/dlq/vms; pso_tools `xboxdlqconv` | reference |
| BML | archive of models/textures | GC/BB | pso_tools `bmltool`, NS `BMLArchive.cc` | reference |
| AFS | archive (also confirmed by Rappy RE) | GC | NS `AFSArchive.cc`, Rappy `crates/rappy-assets` | confirmed (Rappy) |
| GSL | BB archive (`data.gsl`) | BB | NS `GSLArchive.cc` | reference |
| PPK / `.ar` | archives | various | NS `PPKArchive.cc`, pso_tools `pso_artool` | reference |
| Item parameter / rare tables (`ItemPMT`, `ItemRT`, `ItemPT`) | drops, item stats | per version | SYL-S `pmtdata.c rtdata.c ptdata.c`, NS `ItemParameterTable.cc RareItemSet.cc` | reference — **Sega data, operator-supplied only** |
| Map `.dat/.evt` | enemy/object layout | per version | NS `Map.cc`, pso_tools `quest_enemies` | reference |
| Quest metadata JSON | server-side quest options | NS only | NS `system/quests/retrieval/q058.json` | reference |

Rules for rappy-server:
- No game file is committed or packaged; operators supply them into `content/` (gitignored).
- Quest targeting is by (profile, language); a quest is only offered to clients its version tag matches.
- Download-quest encryption seeds derived from serial numbers are credentials-adjacent: never logged.
