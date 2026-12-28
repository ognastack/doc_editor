param(
    [Parameter(Mandatory = $true)][string]$BinaryPath,
    [Parameter(Mandatory = $true)][string]$Tag,
    [Parameter(Mandatory = $true)][string]$ArchLabel,
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$StageName = "doc-editor-$Tag-windows-$ArchLabel"
$WorkDir = Join-Path ([System.IO.Path]::GetTempPath()) ("doc-editor-pkg-" + [System.Guid]::NewGuid().ToString("N"))
$StageDir = Join-Path $WorkDir $StageName

try {
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
    Copy-Item -LiteralPath $BinaryPath -Destination (Join-Path $StageDir "doc-editor.exe")
    # The `doc` command (the editor API), built beside the app; its terminal puts it on PATH.
    $DocPath = Join-Path (Split-Path -Parent $BinaryPath) "doc.exe"
    if (-not (Test-Path -LiteralPath $DocPath)) { throw "missing $DocPath (build -p doc_cli)" }
    Copy-Item -LiteralPath $DocPath -Destination (Join-Path $StageDir "doc.exe")
    Copy-Item -LiteralPath (Join-Path $RootDir "README.md") -Destination $StageDir
    Copy-Item -LiteralPath (Join-Path $RootDir "LICENSE") -Destination $StageDir
    # The fonts built into the app are under the SIL Open Font License, which travels with them.
    $Fonts = Join-Path $RootDir "crates/doc_ui/assets/fonts"
    Copy-Item -LiteralPath (Join-Path $Fonts "inter/OFL.txt") -Destination (Join-Path $StageDir "Inter-OFL.txt")
    Copy-Item -LiteralPath (Join-Path $Fonts "jetbrains-mono/OFL.txt") -Destination (Join-Path $StageDir "JetBrainsMono-OFL.txt")

    $ZipPath = Join-Path $OutDir "$StageName.zip"
    if (Test-Path $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal
    Write-Host "Packaged Windows artifact: $ZipPath"
    Get-Item -LiteralPath $ZipPath | Format-Table Name, Length
}
finally {
    if (Test-Path $WorkDir) {
        Remove-Item -LiteralPath $WorkDir -Recurse -Force
    }
}
