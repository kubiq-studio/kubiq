# The PowerShell port of `uv-run.sh`: run a `_tools/` script that a build can do without.
# `uv-run.ps1 <what> <script> [args]`. Keep the two in step.

$what = $args[0]
$rest = @($args | Select-Object -Skip 1)
if ($env:KUBIQ_UV -eq 'off') {
    Write-Host "skipped: $what (KUBIQ_UV is off)"
    exit 0
}
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    Write-Host "skipped: $what (uv is not on PATH)"
    exit 0
}
& uv run @rest
if ($LASTEXITCODE -ne 0) {
    Write-Host "failed: $what. To build without it, use ``just uv=off <recipe>``"
    exit 1
}
