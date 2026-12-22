# Running rappy-server on Windows

Needs 64-bit Windows 10 or 11. Nothing else to install.

## 1. Unpack

Unpack the zip to a folder you can write to, for example `C:\rappy-server`. Not under `Program Files`.

Windows may warn about an unknown publisher, because the programs aren't signed. Check the zip's hash against the
release page first:

```powershell
Get-FileHash .\rappy-server-*-windows-x86_64.zip
```

## 2. Configure

In the unpacked folder:

```powershell
Copy-Item config\rappy.example.toml config\rappy.toml
notepad config\rappy.toml
```

Enable `[gc_login]` to accept players, and `[web]` and `[admin]` for the public site and the admin console. Then
check the file, and set the console's password (at least 10 characters):

```powershell
.\rappy-server.exe check-config
"<password>" | .\rappy-server.exe admin set-password
```

## 3. Start

Run `rappy-server-tray.exe`. It puts an icon in the notification area, with a menu for everything else. Or run
`.\rappy-server.exe run` in a terminal.

The server keeps its database, backups and logs in `data\`, and your quests and game data in `content\`.

## Update

1. Exit the server.
2. Run `.\rappy-server.exe backup create`. An older version can't open a database that a newer one has updated.
3. Copy the new files over the old ones. `config\rappy.toml`, `data\` and `content\` aren't in the zip, so they stay.

## More

- [Quests and game data](https://github.com/ripcrispy/rappy-server/blob/main/docs/guides/CONTENT.md): never part of a
  release, you supply them
- [Accounts and moderation](https://github.com/ripcrispy/rappy-server/blob/main/docs/guides/ACCOUNTS.md)
- [All guides](https://github.com/ripcrispy/rappy-server#documentation)
