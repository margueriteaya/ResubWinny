param(
    [switch]$SkipFrontend,
    [switch]$SkipFuzz,
    [switch]$RequireLibmpvRuntime,
    [string]$LibmpvReceipt
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$hasLibmpvReceipt = $PSBoundParameters.ContainsKey('LibmpvReceipt')
$resolvedLibmpvReceipt = $null
if ($hasLibmpvReceipt) {
    if ([string]::IsNullOrWhiteSpace($LibmpvReceipt)) {
        throw '-LibmpvReceipt cannot be empty or whitespace.'
    }
    $resolvedLibmpvReceipt = [IO.Path]::GetFullPath($LibmpvReceipt, (Get-Location).Path)
    if (-not (Test-Path -LiteralPath $resolvedLibmpvReceipt -PathType Leaf)) {
        throw "libmpv receipt file does not exist: $resolvedLibmpvReceipt"
    }
}

Push-Location $root
try {
    $nodeVersionFile = Join-Path $root '.node-version'
    if (-not (Test-Path -LiteralPath $nodeVersionFile -PathType Leaf)) {
        throw "Required Node.js version file is missing: $nodeVersionFile"
    }
    $expectedNodeSpec = (Get-Content -Raw -LiteralPath $nodeVersionFile).Trim()
    if ($expectedNodeSpec -notmatch '^\d+$') {
        throw "Invalid Node.js major version in .node-version: '$expectedNodeSpec'."
    }
    $expectedNodeMajor = [int]$expectedNodeSpec

    if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
        throw "ResubWinny requires Node.js $expectedNodeMajor.x (pinned in .node-version), but 'node' was not found on PATH."
    }

    $previousErrorActionPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $rawNodeVersion = ((& node --version 2>&1) | Out-String).Trim()
        $nodeExitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
    }
    if ($nodeExitCode -ne 0) {
        throw "ResubWinny requires Node.js $expectedNodeMajor.x (pinned in .node-version). 'node --version' failed with exit code ${nodeExitCode}: $rawNodeVersion"
    }
    if ($rawNodeVersion -notmatch '^v?(\d+)(?:\.\d+\.\d+.*)?$') {
        throw "ResubWinny requires Node.js $expectedNodeMajor.x (pinned in .node-version). Could not parse 'node --version' output: '$rawNodeVersion'."
    }
    $actualNodeMajor = [int]$Matches[1]
    if ($actualNodeMajor -ne $expectedNodeMajor) {
        throw "ResubWinny requires Node.js $expectedNodeMajor.x (pinned in .node-version). Found $rawNodeVersion."
    }
    cargo fmt --check
    if ($LASTEXITCODE -ne 0) { throw 'Worker formatting check failed.' }

    cargo fmt --manifest-path studio-tauri/src-tauri/Cargo.toml --check
    if ($LASTEXITCODE -ne 0) { throw 'Desktop formatting check failed.' }

    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw 'Worker tests failed.' }

    cargo test --workspace --features libaribtlv
    if ($LASTEXITCODE -ne 0) { throw 'Native TLV Worker tests failed.' }

    cargo clippy --workspace --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Worker lint failed.' }

    cargo clippy --workspace --all-targets --features libaribtlv -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Native TLV Worker lint failed.' }

    cargo test --manifest-path studio-tauri/src-tauri/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw 'Desktop tests failed.' }

    cargo clippy --manifest-path studio-tauri/src-tauri/Cargo.toml --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'Desktop lint failed.' }

    if (-not $SkipFrontend) {
        if (-not (Test-Path -LiteralPath studio-tauri/node_modules)) {
            throw 'Frontend dependencies are missing. Run npm ci --prefix studio-tauri.'
        }
        npm run build --prefix studio-tauri
        if ($LASTEXITCODE -ne 0) { throw 'Frontend build failed.' }
    }

    if (-not $SkipFuzz) {
        cargo check --manifest-path fuzz/Cargo.toml
        if ($LASTEXITCODE -ne 0) { throw 'Fuzz target check failed.' }
    }

    $upstreamArguments = @{}
    if ($RequireLibmpvRuntime) {
        if (-not $IsWindows) {
            throw '-RequireLibmpvRuntime is supported only on Windows.'
        }
        $upstreamArguments['RequireRuntime'] = $true
    }
    if ($hasLibmpvReceipt) {
        $upstreamArguments['LibmpvReceipt'] = $resolvedLibmpvReceipt
    }
    ./scripts/check-upstreams.ps1 @upstreamArguments

    ./scripts/generate-license-report.ps1 -Check
    if ($LASTEXITCODE -ne 0) { throw 'Dependency license inventory check failed.' }

    Write-Output 'ResubWinny quality gate passed.'
} finally {
    Pop-Location
}
