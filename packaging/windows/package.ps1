# Build the Windows release archive: dist\rappy-server-<version>-windows-x86_64.zip with both programs, the example
# config, WINDOWS.md, README and licences. No game data: quests and map files stay operator-supplied.
# Needs Rust, the Visual Studio C++ Build Tools and Python.
$ErrorActionPreference = 'Stop'
$root = Resolve-Path "$PSScriptRoot\..\.."
$triple = 'x86_64-pc-windows-msvc'
Push-Location $root
try {
    # Build the C runtime in, so the programs run without the Visual C++ Redistributable.
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    cargo build --release --locked --target $triple -p rappy-server --bins
    if ($LASTEXITCODE) { throw 'build failed' }

    $version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
    $name = "rappy-server-$version-windows-x86_64"
    $stage = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid())
    $dir = New-Item -ItemType Directory "$stage\$name\config"
    $dir = $dir.Parent.FullName
    Copy-Item "target\$triple\release\rappy-server.exe", "target\$triple\release\rappy-server-tray.exe",
        packaging\windows\WINDOWS.md, README.md, LICENSE $dir
    Copy-Item config\rappy.example.toml "$dir\config"
    Copy-Item LICENSES $dir -Recurse
    python packaging\third_party_licenses.py $triple "$dir\LICENSES\third-party.txt"
    if ($LASTEXITCODE) { throw 'collecting licences failed' }

    New-Item -ItemType Directory -Force dist | Out-Null
    # Windows' own tar: Compress-Archive in Windows PowerShell writes backslash paths that other systems misread.
    & "$env:SystemRoot\System32\tar.exe" -a -cf "dist\$name.zip" -C $stage $name
    if ($LASTEXITCODE) { throw 'making the zip failed' }
    Remove-Item $stage -Recurse -Force
    "dist\$name.zip"
} finally {
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Pop-Location
}
