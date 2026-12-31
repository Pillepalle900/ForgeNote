# Builds target\release\forgenote.exe and, if Inno Setup 6 is installed, ForgeNote-Setup.exe.
# .\build.ps1          EXE + installer
# .\build.ps1 test     any cargo command with the same environment
Set-Location $PSScriptRoot

# The Rust GNU toolchain needs dlltool and windres (WinLibs). MSVC does not.
$w = Get-Item "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\BrechtSanders.WinLibs*\mingw64\bin" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($w) { $env:PATH = "$($w.FullName);$env:PATH" }

# Rust writes source paths into panic messages: without this, the Windows user name would end up in the EXE.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$sep = [char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~$sep--remap-path-prefix=$cargoHome=cargo"

if ($args) { cargo @args; exit $LASTEXITCODE }
cargo build --release
if ($LASTEXITCODE) { exit $LASTEXITCODE }

$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { Write-Host 'No installer built: winget install JRSoftware.InnoSetup'; exit 0 }
& $iscc /Qp installer.iss
exit $LASTEXITCODE
