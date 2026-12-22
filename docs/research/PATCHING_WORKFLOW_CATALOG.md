# Patching workflow catalogue

| Platform | Mechanism | Reference | Server-side role for rappy-server |
|---|---|---|---|
| Dreamcast | **Boot disc** (pso_patcher) detects game revision at run time and patches memory: server redirect, v2 Ultimate map fix, Hunter's Licence check disable, optional BGM table | pso_patcher `README` (GPL-3.0; includes KallistiOS-derived files, `AUTHORS.KOS`, `README.3rdparty`) | none at runtime; document how operators build/obtain a redirecting disc. DNS redirection (§DNS) is the alternative |
| PC v2 | **Launcher + injected DLL**: Yggdrasill starts `pso.exe -online` via `DetourCreateProcessWithDll`; Mithos (d3d8/dinput8 wrapper) rewrites the server address and applies in-memory fixes using `VirtualProtectEx` | Yggdrasill `Yggdrasill/YggdrasillDlg.cpp`, `Mithos/dllmain.cpp` (GPL-3.0) | legacy patch protocol (below) for data files; server address via launcher config |
| PC v2 / BB | **Legacy patch protocol** on TCP 10000/10001 (PC), 11000/11001 (BB): welcome 0x02, login 0x04, directory walk 0x09/0x0A, file checks 0x0C/0x0F, sends 0x06/0x07/0x08, redirect 0x14 | patch_server `src/patch_packets.h`; NS `CommandFormats.hh` patch section | implement in Phase 7 as its own adapter |
| GC (retail) | No file patch channel. Redirection via DNS. Code patches only through server-sent client functions (0xB2) — NS supports on Plus behind a flag; SYL-L says Plus disconnects on 0xB2 | NS README "Memory patches"; SYL-L `handle_gclogine` | none initially; 0xB2 disabled for Plus until Q6 resolved |
| GC (Rappy) | Native client; no patching. Updates are Rappy's own concern | Rappy README | optional modern HTTPS manifest later, never required |
| BB | Patch server + data files in client dir must match server maps | NS README "Client patch directories" | Phase 5/7 |

Never distributed by rappy-server: patched executables, disc images or game files.
