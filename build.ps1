# Baut target\release\forgenote.exe und, falls Inno Setup 6 da ist, ForgeNote-Setup.exe.
# .\build.ps1          EXE + Installer
# .\build.ps1 test     beliebiger cargo-Befehl mit derselben Umgebung
Set-Location $PSScriptRoot

# Die GNU-Toolchain von Rust braucht dlltool und windres (WinLibs). Mit MSVC ist das nicht nötig.
$w = Get-Item "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs*\mingw64\bin" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($w) { $env:PATH = "$($w.FullName);$env:PATH" }

# Rust schreibt Quellpfade in Panic-Meldungen: ohne das hier stünde der Windows-Benutzername in der EXE.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$sep = [char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~$sep--remap-path-prefix=$cargoHome=cargo"

if ($args) { cargo @args; exit $LASTEXITCODE }
cargo build --release
if ($LASTEXITCODE) { exit $LASTEXITCODE }

$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { Write-Host 'Kein Installer gebaut: winget install JRSoftware.InnoSetup'; exit 0 }
& $iscc /Qp installer.iss
exit $LASTEXITCODE
