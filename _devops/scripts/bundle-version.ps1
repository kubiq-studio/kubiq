# The bundle version shown in the app's footer and in web-export output — the PowerShell port of
# bundle-version.sh, which the Justfile runs on Windows. Same precedence, same output, printed on
# stdout with no trailing newline.
#
# Precedence:
#   1. KUBIQ_VERSION already in the environment — used verbatim.
#   2. A clean working tree whose HEAD carries a tag starting with "v" — that tag.
#   3. No git available (or not inside a repo) — dev-<kubiq-app version>-<UTC timestamp>.
#   4. Anything else (dirty tree, or clean but untagged) — dev-<UTC timestamp>-<8-char hash>.
$ErrorActionPreference = 'Stop'

if ($env:KUBIQ_VERSION) {
    [Console]::Out.Write($env:KUBIQ_VERSION)
    exit 0
}

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$timestamp = (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmm')

$inRepo = $false
if (Get-Command git -ErrorAction SilentlyContinue) {
    git -C $repoRoot rev-parse --is-inside-work-tree 2>$null | Out-Null
    $inRepo = ($LASTEXITCODE -eq 0)
}

if (-not $inRepo) {
    $cargo = Join-Path $repoRoot 'crates\kubiq-app\Cargo.toml'
    $line = Select-String -Path $cargo -Pattern '^version *= *"([^"]*)"' | Select-Object -First 1
    [Console]::Out.Write("dev-$($line.Matches[0].Groups[1].Value)-$timestamp")
    exit 0
}

if (-not (git -C $repoRoot status --porcelain)) {
    $tag = git -C $repoRoot tag --points-at HEAD | Where-Object { $_ -like 'v*' } | Select-Object -First 1
    if ($tag) {
        [Console]::Out.Write($tag)
        exit 0
    }
}

$hash = git -C $repoRoot rev-parse --short=8 HEAD
[Console]::Out.Write("dev-$timestamp-$hash")
