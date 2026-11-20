[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version,

    [ValidateSet('debug', 'release')]
    [string]$Configuration = 'release',

    [string]$OutputDir = 'dist'
)

$ErrorActionPreference = 'Stop'

$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$cargoToml = Join-Path $repoRoot 'Cargo.toml'
$manifest = Get-Content -LiteralPath $cargoToml -Raw
$manifestVersion = [regex]::Match(
    $manifest,
    '(?m)^version\s*=\s*"([^"]+)"'
).Groups[1].Value
if ($manifestVersion -ne $Version) {
    throw "Requested version $Version does not match Cargo.toml version $manifestVersion."
}

if (-not [IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir = Join-Path $repoRoot $OutputDir
}
$OutputDir = [IO.Path]::GetFullPath($OutputDir)
$stageName = "Scroll-$Version-windows-x64"
$stageDir = [IO.Path]::GetFullPath((Join-Path $OutputDir $stageName))
if (-not $stageDir.StartsWith($OutputDir, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Staging directory escaped the output directory: $stageDir"
}

$exe = Join-Path $repoRoot "target\$Configuration\scroll.exe"
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "Missing release executable: $exe. Run cargo build first."
}

$files = @(
    @{ Source = $exe; Name = 'scroll.exe' },
    @{ Source = (Join-Path $repoRoot 'README.md'); Name = 'README.md' },
    @{ Source = (Join-Path $repoRoot 'CHANGELOG.md'); Name = 'CHANGELOG.md' },
    @{ Source = (Join-Path $repoRoot 'LICENSE'); Name = 'LICENSE' }
)
foreach ($file in $files) {
    if (-not (Test-Path -LiteralPath $file.Source -PathType Leaf)) {
        throw "Missing packaging input: $($file.Source)"
    }
}

New-Item -ItemType Directory -Path $OutputDir -Force | Out-Null
if (Test-Path -LiteralPath $stageDir) {
    Remove-Item -LiteralPath $stageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $stageDir | Out-Null
foreach ($file in $files) {
    Copy-Item -LiteralPath $file.Source -Destination (Join-Path $stageDir $file.Name)
}

$zipPath = Join-Path $OutputDir "$stageName.zip"
if (Test-Path -LiteralPath $zipPath) {
    Remove-Item -LiteralPath $zipPath -Force
}
Compress-Archive -Path (Join-Path $stageDir '*') -DestinationPath $zipPath -CompressionLevel Optimal

Write-Output "Staged: $stageDir"
Write-Output "Archive: $zipPath"
