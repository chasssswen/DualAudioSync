param(
    [Parameter(Mandatory)] [object[]]$Packages,
    [Parameter(Mandatory)] [string]$Destination
)

$ErrorActionPreference = 'Stop'
$thirdParty = $Packages | Where-Object source | Sort-Object name, version
$boost = $thirdParty | Where-Object name -eq 'error-code' | Select-Object -First 1
$apache = $thirdParty | Where-Object name -eq 'serde' | Select-Object -First 1
$text = [Text.StringBuilder]::new()
[void]$text.AppendLine("DualAudio Sync - third-party software notices")
[void]$text.AppendLine("The original, unmodified Rust crate sources are available at the URLs below.")
foreach ($pkg in $thirdParty) {
    $root = Split-Path -Parent $pkg.manifest_path
    $files = @(Get-ChildItem -LiteralPath $root -File | Where-Object Name -Match '^(LICENSE|LICENCE|COPYRIGHT|COPYING|NOTICE)' | Sort-Object Name)
    # Several crates ship only their workspace license reference.
    if ($pkg.repository -like 'https://github.com/emilk/egui*') {
        $files += Get-Item -LiteralPath "$PSScriptRoot\egui-LICENSE-MIT.txt"
    }
    if ($pkg.name -eq 'epaint_default_fonts') {
        $files += Get-ChildItem -LiteralPath "$root\fonts" -Filter '*.txt' | Sort-Object Name
    }
    if (!$files.Count -and $pkg.license -eq 'BSL-1.0') {
        $files += Get-Item -LiteralPath (Join-Path (Split-Path $boost.manifest_path) 'LICENSE')
    }
    if (!$files.Count -and $pkg.license -eq 'Apache-2.0') {
        $files += Get-Item -LiteralPath (Join-Path (Split-Path $apache.manifest_path) 'LICENSE-APACHE')
    }
    if (!$files.Count) { throw "Missing license text for $($pkg.name)" }
    [void]$text.AppendLine("`n------------------------------------------------------------")
    [void]$text.AppendLine("$($pkg.name) $($pkg.version) | $($pkg.license)")
    [void]$text.AppendLine("https://crates.io/crates/$($pkg.name)/$($pkg.version)")
    foreach ($file in $files) {
        [void]$text.AppendLine()
        [void]$text.AppendLine([IO.File]::ReadAllText($file.FullName).TrimEnd())
    }
}
[IO.File]::WriteAllText($Destination, $text.ToString(), [Text.UTF8Encoding]::new($false))
