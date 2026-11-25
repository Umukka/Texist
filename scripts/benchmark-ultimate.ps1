$ErrorActionPreference = 'Stop'

$repoDir = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$crateDir = Join-Path $repoDir 'texist'
$outputDir = Join-Path $repoDir 'benchmarks'
$null = New-Item -ItemType Directory -Force -Path $outputDir
$benchTargets = @(
    '--bench', 'editor-session-rope-only',
    '--bench', 'editor-session-combined',
    '--bench', 'editor-session-anchor-only'
)

Push-Location $crateDir
try {
    Write-Host 'Running timing benchmarks...'
    & cargo bench --locked --manifest-path Cargo.toml @benchTargets -- --color never *> (Join-Path $outputDir 'timing-results.txt')
    if ($LASTEXITCODE -ne 0) { throw "Timing benchmarks failed with exit code $LASTEXITCODE" }

    Write-Host 'Running memory profiles...'
    & cargo bench --locked --manifest-path Cargo.toml --features bench-memory @benchTargets -- --profile-memory *> (Join-Path $outputDir 'memory-results.txt')
    if ($LASTEXITCODE -ne 0) { throw "Memory profiles failed with exit code $LASTEXITCODE" }
}
finally {
    Pop-Location
}

Write-Host "Done. Results are under $outputDir"
