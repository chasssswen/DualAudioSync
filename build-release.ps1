# Build a portable x64 release. Pass -WixBin to also produce a per-user MSI.
[CmdletBinding()]
param([string]$WixBin)

$ErrorActionPreference = "Stop"
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
$oldPath = $env:PATH
$oldTargetDir = $env:CARGO_TARGET_DIR
Push-Location $PSScriptRoot
try {
    $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
    if (!(Get-Command windres.exe -ErrorAction SilentlyContinue)) {
        $tool = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\MartinStorsjo*\*\bin\windres.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($tool) { $env:Path = "$($tool.DirectoryName);$env:Path" }
    }
    $triple = ((rustc -vV | Select-String '^host:').Line -split ' ')[1]
    if ($triple -notlike 'x86_64-pc-windows-*') { throw "Use a Windows x64 Rust toolchain." }
    if (!$env:CARGO_TARGET_DIR -and $PSScriptRoot -match '[^\x00-\x7F]' -and !(Test-Path '.cargo\config.toml')) {
        $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'DualAudioSync\cargo-target'
    }

    cargo test --workspace --locked
    if ($LASTEXITCODE) { throw "Tests failed." }

    # Keep local account names and workspace paths out of release binaries.
    $flags = @()
    if ($env:CARGO_ENCODED_RUSTFLAGS) {
        $flags += $env:CARGO_ENCODED_RUSTFLAGS -split [char]31
    } elseif ($env:RUSTFLAGS) {
        $flags += $env:RUSTFLAGS -split ' +'
    }
    foreach ($base in @($env:USERPROFILE, $PWD.Path)) {
        $flags += "--remap-path-prefix=$base=."
        $flags += "--remap-path-prefix=$($base.Replace('\', '/'))=."
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31

    $events = cargo build --workspace --release --locked --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw "Release build failed." }
    $messages = $events | ForEach-Object { ConvertFrom-Json -InputObject $_ }
    $app = $messages | Where-Object { $_.executable -and $_.target.name -eq 'dual-audio-sync' } | Select-Object -Last 1
    $cli = $messages | Where-Object { $_.executable -and $_.target.name -eq 'dual-audio-cli' } | Select-Object -Last 1
    $build = $messages | Where-Object { $_.reason -eq 'build-script-executed' -and $_.package_id -eq $app.package_id } | Select-Object -Last 1
    $ico = Join-Path $build.out_dir 'DualAudioSync.ico'
    $metadata = cargo metadata --locked --format-version 1 --filter-platform $triple | ConvertFrom-Json
    if ($LASTEXITCODE) { throw "Cannot read Cargo metadata." }
    $version = ($metadata.packages | Where-Object name -eq 'app-client').version
    $stem = "DualAudioSync-v$version-windows-x64"
    $dist = (New-Item -ItemType Directory -Force -Path 'dist').FullName
    $work = (New-Item -ItemType Directory -Force -Path "target\package\$([guid]::NewGuid())").FullName
    $payload = (New-Item -ItemType Directory -Path "$work\DualAudioSync").FullName

    Copy-Item -LiteralPath $app.executable, $cli.executable, 'LICENSE', 'packaging\README.txt' -Destination $payload
    & "$PSScriptRoot\packaging\notices.ps1" -Packages $metadata.packages -Destination "$payload\THIRD-PARTY-NOTICES.txt"
    $zip = "$work\$stem.zip"
    Compress-Archive -LiteralPath $payload -DestinationPath $zip -CompressionLevel Optimal
    $artifacts = @($zip)

    if ($WixBin) {
        $wix = (Resolve-Path -LiteralPath $WixBin).Path
        & "$wix\candle.exe" -nologo -arch x64 "-dVersion=$version" "-dPayload=$payload" "-dIconFile=$ico" -out "$work\app.wixobj" 'packaging\DualAudioSync.wxs'
        if ($LASTEXITCODE) { throw "WiX compilation failed." }
        $msi = "$work\$stem.msi"
        & "$wix\light.exe" -nologo -spdb -out $msi "$work\app.wixobj"
        if ($LASTEXITCODE) { throw "WiX linking failed." }
        $artifacts += $msi
    }

    $sums = foreach ($file in $artifacts) {
        "$((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant())  $(Split-Path -Leaf $file)"
    }
    $sums | Set-Content -LiteralPath "$work\SHA256SUMS.txt" -Encoding ascii
    Copy-Item -LiteralPath $artifacts -Destination $dist -Force
    Copy-Item -LiteralPath "$work\SHA256SUMS.txt", $ico -Destination $dist -Force

    # Replace each file without killing a running tray instance.
    foreach ($exe in @($app.executable, $cli.executable)) {
        $name = Split-Path -Leaf $exe
        $installed = Join-Path $dist $name
        if (Test-Path -LiteralPath $installed) {
            $staged = Join-Path $work $name
            Copy-Item -LiteralPath $exe -Destination $staged
            [IO.File]::Replace($staged, $installed, "$work\$name.previous")
        } else {
            Copy-Item -LiteralPath $exe -Destination $installed
        }
    }
    Write-Output "Built DualAudio Sync v$version in $dist"
    $sums
} finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    $env:PATH = $oldPath
    $env:CARGO_TARGET_DIR = $oldTargetDir
}
