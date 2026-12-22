# Connecting with Dolphin

For PSO Episode I & II Plus, US version (game ID `GPOE8P`).

## Players

The server's public site shows these steps, with the AR code for that server, on its **How to connect** tab.

1. Get a serial number and access key (the site's **Register** tab, or from the server's operator).
2. In Dolphin: Config → GameCube → SP1 = **Broadband Adapter (HLE)**, and Config → General → **Enable Cheats**.
3. Right-click the game → Properties → AR Codes → Add New, paste the server's code and tick it.
4. In the game's network settings choose automatic IP, automatic DNS and no proxy, then go online.
5. Enter the serial number and access key. Any password works.
6. **Before you close Dolphin**, choose **Quit Game** and wait for the character select screen. During online play the
   game saves only equipped items; the rest are saved when you quit.
   The server can [change that](CONTENT.md#keep-items-after-a-crash).

## How the AR code works

The game dials a fixed host name on port 9103. The code writes the server's IP address over that name, so the game
connects straight to the server without a DNS lookup.

```text
0443EDA0 3132372E    write "127." at 0x8043EDA0
0443EDA4 302E302E    write "0.0."
0443EDA8 33000000    write "3", then a zero that ends the name
```

- `04` = write 4 bytes, at `0x80` + the rest of the address.
- The values are the address's characters in ASCII.

The public site builds the code from the server's config (see [WEB.md](WEB.md#public-site)).

## Hosting and playing on the same Windows PC

Dolphin gives the game the PC's own address, and the game won't connect to a server at its own address. So use two
loopback addresses:

| | Address |
|---|---|
| Server (`[gc_login] bind`) | `127.0.0.3:9103` |
| Dolphin's console | `127.0.0.2` |
| AR code | the one above (`127.0.0.3`) |

Start Dolphin with the console's address (Dolphin's saved settings stay as they are):

```powershell
Dolphin.exe -C Dolphin.Core.BBA_BUILTIN_IP=127.0.0.2
```

- A licence can be online once at a time. A second player needs a second Dolphin with its own memory card and
  licence.
- Don't load save states made before going online: they bring back an old copy of the memory card.

## Troubleshooting

| Error | Cause |
|---|---|
| No.102 at "Connecting to the DNS server" | The AR code isn't active (cheats off, or the code unticked) |
| No.101 | Nothing answered: the server isn't running, or (same PC) Dolphin was started without `BBA_BUILTIN_IP` |
| Items missing after playing | Dolphin was closed without **Quit Game** (step 6). After a lost connection, press Start on the message first |
| "The network information file … is corrupt" | The network settings save broke in Dolphin's GCI-folder card mode. Remove it from the memory card folder and enter the settings again. |
