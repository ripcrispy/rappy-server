# Reference commit pins

Inspected 2026-12-20. Shallow clones (`--depth 1`, default branch) in `research-refs/`
(gitignored, read-only; never edited). Re-clone at these commits to reproduce any citation.

| Repository | Branch | Commit | Commit date | Licence file (verified) |
|---|---|---|---|---|
| https://github.com/Sylverant/ship_server | master | `29091a8b132d19c0290f86c1b3c6b528cec2de2c` | 2026-06-08 | `COPYING` = AGPL-3.0 |
| https://github.com/Sylverant/login_server | master | `425bd1634c28a950ac3ad397a0429a01fb05c435` | 2026-04-29 | `COPYING` = AGPL-3.0 |
| https://github.com/Sylverant/libsylverant | master | `0900a2b2b1b7e230849fbff60497d7afa9a629f5` | 2025-06-03 | `COPYING` = AGPL-3.0 |
| https://github.com/Sylverant/shipgate | master | `d0f0a3ab3a32aef3a14f79f32a69420442e7d965` | 2023-05-25 | `COPYING` = AGPL-3.0 |
| https://github.com/Sylverant/pso_tools | master | `0b77829e49b147d6528f15dd8de9e8c76cb08e08` | 2023-07-16 | **none at root**; file headers mostly AGPL-3.0, one GPL-3.0 |
| https://github.com/Sylverant/pso_patcher | master | `4ae19181757ed2f50e93e2a51984fc1cf00b4360` | 2023-09-24 | `COPYING` = GPL-3.0 (+ `AUTHORS.KOS`, `README.3rdparty`) |
| https://github.com/Sylverant/Yggdrasill | main | `cefc630411254c322b6d94b4d1d1d4f0c5fa0cff` | 2026-05-01 | `COPYING` = GPL-3.0 |
| https://github.com/Sylverant/patch_server | master | `6fee504bb9d8c40eb5eba8bf8fc3b25fe5e834cf` | 2018-07-03 | `COPYING` = AGPL-3.0 |
| https://github.com/fuzziqersoftware/newserv | master | `e37f12ab1315367595b6bb3be696104679016642` | 2026-12-12 | `LICENSE` = MIT (© 2026 Martin Michelsen) |
| https://github.com/zeroz41/pso-decomp | main | `5a79d15c4b39dc4cc72658fcbd9f6d1de883f984` | 2026-12-18 | `LICENSE` = MIT (© 2026 zeroz41 and contributors) |

No tags were fetched (shallow clone).

Reproduce:

```bash
mkdir research-refs && cd research-refs
git clone https://github.com/Sylverant/ship_server && git -C ship_server checkout 29091a8b132d19c0290f86c1b3c6b528cec2de2c
# ...same pattern for each row
```
