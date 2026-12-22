# Client compatibility matrix (draft)

Nothing below is tested against rappy-server; no protocol listener exists yet. "Evidence" means what the
references document, not what rappy-server does. Profile IDs are internal names, not wire values.

## Profiles

| Profile | Client | Login port (refs) | sub_version / id (refs) | Cipher | Priority |
|---|---|---|---|---|---|
| `dc_v1` | Dreamcast PSO v1 | 9200/9201 (SYL-L), 9000 NTE | — (0x90/0x93 flow) | V2 | High |
| `dc_v2` | Dreamcast PSO v2 | 9200/9201 | 0x9A/0x9D flow | V2 | High |
| `pc_v2` | PSO PC v2 (not BB) | 9300 (SYL-L); 9100 shared, split via 0x19 | 0x9A/0x9D/0x9E flow | V2 | High |
| `gc_ep12` | GC Ep I&II | 9100 / 9001 | 0x30 JP1.02, 0x31 US1.0/1.01, 0x32 PAL50, 0x33 PAL60, 0x34 JP1.03 | V3 | High |
| `gc_ep12_plus` | GC Ep I&II Plus | 9100 | **0x36 US**, 0x35/0x39 JP | V3 | **Highest** |
| `bb` | Blue Burst | 12000+ data, 11000 patch | BB 0x93 login | BB | High |
| (out of scope) | GC Episode III 0x40–0x43, Xbox | 9103/9003/9203/9002 | — | V3 | not planned |

Sources: SYL-L `src/login_server.c` port tables, `src/dclogin.c` `handle_gchlcheck`; NS `system/config.example.json`
`PortConfiguration`. The Rappy client sends sub_version **0x36** (`crates/rappy-network/src/gc_login.rs`).

## Interaction layers (default policy proposal)

| Pairing | Lobby visible/chat | Same game | Evidence / reason |
|---|---|---|---|
| GC Plus ↔ GC Plus (incl. Rappy) | yes | yes | same protocol and data; first slice target |
| GC Plus ↔ GC non-Plus | yes | yes (Ep I/II) | NS groups GC together; Plus differences (version detect 0xB2 crashes Plus per SYL-L) must be handled per client |
| DC v1 ↔ DC v2 / PC v2 | yes | yes, with v1 restrictions | NS default V1/V2 group; v1 barred from Ultimate, Battle, Challenge, and v2 games unless creator allows |
| DC/PC ↔ GC | yes | **no by default** | NS: "if you enable V2/GC compatibility … there will likely be bugs" (items) |
| any ↔ BB | yes (translated) | no by default; Ep4 BB-only | NS fixed restrictions; BB has server-side drops/saves |
| Episode II games | — | GC, (Xbox), BB only | NS fixed restriction |
| Episode III | separate | isolated | out of scope |

Rules are to be encoded as data (`../architecture/OVERVIEW.md` → compatibility policy), defaulting to the
narrowest evidence-backed grouping; widened only with tests.
