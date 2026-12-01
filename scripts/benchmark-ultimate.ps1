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
    & cargo bench --locked --manifest-path Cargo.toml --no-run @benchTargets
    if ($LASTEXITCODE -ne 0) { throw "Benchmark compilation failed with exit code $LASTEXITCODE" }
    & cargo bench --quiet --locked --manifest-path Cargo.toml @benchTargets -- --color never 2>&1 |
        Tee-Object -FilePath (Join-Path $outputDir 'timing-results.txt')
    if ($LASTEXITCODE -ne 0) { throw "Timing benchmarks failed with exit code $LASTEXITCODE" }

    Write-Host 'Running memory profiles...'
    & cargo bench --quiet --locked --manifest-path Cargo.toml @benchTargets -- --profile-memory 2>&1 |
        Tee-Object -FilePath (Join-Path $outputDir 'memory-results.txt')
    if ($LASTEXITCODE -ne 0) { throw "Memory profiles failed with exit code $LASTEXITCODE" }

    Write-Host 'Running tail latency profiles...'
    $latencyPath = Join-Path $outputDir 'latency.csv'
    'suite,fixture,backend,action,samples,p50_us,p90_us,p95_us,p99_us,p99_sparse' |
        Set-Content -Encoding ascii -Path $latencyPath
    & cargo bench --quiet --locked --manifest-path Cargo.toml `
        --bench editor-session-combined --bench editor-session-anchor-only -- `
        --profile-latency --latency-no-header |
        Add-Content -Encoding ascii -Path $latencyPath
    if ($LASTEXITCODE -ne 0) { throw "Tail latency profiles failed with exit code $LASTEXITCODE" }
}
finally {
    Pop-Location
}

Write-Host "Done. Results are under $outputDir"
