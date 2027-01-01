param(
    [ValidateSet('Bundle', 'Executable')]
    [string]$Target = 'Bundle',

    [ValidateSet('Bundled', 'External', 'Preinstalled')]
    [string]$Libmpv = 'Bundled',

    [string]$LibmpvReceipt,

    [switch]$Check,
    [switch]$SkipNpmInstall
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$hasLibmpvReceipt = $PSBoundParameters.ContainsKey('LibmpvReceipt')
$resolvedLibmpvReceipt = $null
if ($hasLibmpvReceipt) {
    if ([string]::IsNullOrWhiteSpace($LibmpvReceipt)) {
        throw '-LibmpvReceipt cannot be empty or whitespace.'
    }
    if ($Libmpv -ne 'Preinstalled') {
        throw '-LibmpvReceipt is only supported when -Libmpv Preinstalled is selected.'
    }
    $resolvedLibmpvReceipt = [IO.Path]::GetFullPath($LibmpvReceipt, (Get-Location).Path)
    if (-not (Test-Path -LiteralPath $resolvedLibmpvReceipt -PathType Leaf)) {
        throw "libmpv receipt file does not exist: $resolvedLibmpvReceipt"
    }
}

function Invoke-Checked([string]$Label, [scriptblock]$Command) {
    Write-Host "`n==> $Label"
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE."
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

    if (-not $env:RESUBWINNY_RELEASE_TIER) {
        $env:RESUBWINNY_RELEASE_TIER = 'Development'
    }
    if (-not $env:RESUBWINNY_BUILD_COMMIT) {
        $env:RESUBWINNY_BUILD_COMMIT = (& git rev-parse --verify HEAD).Trim()
    }
    if (-not $SkipNpmInstall) {
        Invoke-Checked 'Install pinned frontend dependencies' {
            npm ci --prefix studio-tauri
        }
    } elseif (-not (Test-Path -LiteralPath 'studio-tauri\node_modules' -PathType Container)) {
        throw 'Frontend dependencies are missing. Remove -SkipNpmInstall or run npm ci --prefix studio-tauri.'
    }

    $tauriArguments = @('run', 'tauri', '--prefix', 'studio-tauri', '--', 'build')
    if ($Target -eq 'Executable') {
        $tauriArguments += '--no-bundle'
    }

    # Tauri copies bundled resources beside the executable. Remove only the
    # previous staged runtime so switching profiles cannot silently retain it.
    $stagedLibmpv = Join-Path $root 'build\cargo\release\libmpv-2.dll'
    if (Test-Path -LiteralPath $stagedLibmpv -PathType Leaf) {
        Remove-Item -LiteralPath $stagedLibmpv -Force
    }

    if ($Libmpv -eq 'Bundled') {
        if (-not $IsWindows) {
            throw 'The bundled libmpv profile is currently available only on Windows. Use -Libmpv External on this platform.'
        }

        Write-Host "`n==> Install and verify the pinned Windows libmpv runtime"
        ./scripts/setup-libmpv.ps1
        $tauriArguments += @('--config', 'src-tauri/tauri.windows-libmpv.conf.json')
    } elseif ($Libmpv -eq 'Preinstalled') {
        if (-not $IsWindows) {
            throw 'The preinstalled libmpv profile is currently available only on Windows. Use -Libmpv External on this platform.'
        }

        Write-Host "`n==> Verify preinstalled Windows libmpv runtime"
        $libmpvDir = Join-Path $root 'third_party\libmpv\windows-x86_64'
        $preinstalledDll = Join-Path $libmpvDir 'libmpv-2.dll'
        $preinstalledImport = Join-Path $libmpvDir 'libmpv.dll.a'
        if (-not (Test-Path -LiteralPath $preinstalledDll -PathType Leaf) -or
            -not (Test-Path -LiteralPath $preinstalledImport -PathType Leaf)) {
            throw "Preinstalled libmpv files are missing from $libmpvDir. Expected libmpv-2.dll and libmpv.dll.a."
        }
        $tauriArguments += @('--config', 'src-tauri/tauri.windows-libmpv.conf.json')
    }

    if ($Check) {
        Write-Host "`n==> Run the quality gate"
        $checkArguments = @{
            SkipFrontend = $true
        }
        if ($Libmpv -in @('Bundled', 'Preinstalled')) {
            $checkArguments['RequireLibmpvRuntime'] = $true
        }
        if ($hasLibmpvReceipt) {
            $checkArguments['LibmpvReceipt'] = $resolvedLibmpvReceipt
        }
        ./scripts/check.ps1 @checkArguments
    } elseif ($hasLibmpvReceipt) {
        Write-Host "`n==> Validate preinstalled Windows libmpv against receipt"
        ./scripts/check-upstreams.ps1 -RequireRuntime -LibmpvReceipt $resolvedLibmpvReceipt
    }

    # WiX derives the installed filename from each source basename and ignores
    # Tauri's resource destination alias. Stage licenses with unique basenames
    # so multiple upstream LICENSE files cannot collide in the MSI.
    $bundleLicenseDirectory = Join-Path $root 'build\bundle-resources\licenses'
    [IO.Directory]::CreateDirectory($bundleLicenseDirectory) | Out-Null
    $bundleLicenses = [ordered]@{
        'third_party\libaribcaption\LICENSE' = 'libaribcaption-MIT.txt'
        'third_party\libaribtlv\LICENSE' = 'libaribtlv-MIT.txt'
        'third_party\zlib\LICENSE' = 'zlib-License.txt'
    }
    foreach ($license in $bundleLicenses.GetEnumerator()) {
        Copy-Item -LiteralPath (Join-Path $root $license.Key) `
            -Destination (Join-Path $bundleLicenseDirectory $license.Value) `
            -Force
    }

    $profile = switch ($Libmpv) {
        'Bundled' { 'bundled libmpv' }
        'Preinstalled' { 'preinstalled libmpv' }
        default { 'external libmpv' }
    }
    Invoke-Checked "Build ResubWinny ($Target, $profile)" {
        npm @tauriArguments
    }

    if ($IsWindows -and $Target -eq 'Bundle') {
        ./scripts/merge-msi-languages.ps1
    }

    Write-Host "`nResubWinny build completed."
    Write-Host 'Executable: build/cargo/release/resubwinny-studio.exe'
    if ($Target -eq 'Bundle') {
        Write-Host 'Installers: build/cargo/release/bundle/'
    }
    if ($Libmpv -eq 'Bundled') {
        Write-Warning 'This build contains the pinned development libmpv DLL. Do not publish it until the matching corresponding-source archive and receipt have passed the public-release gate.'
    } elseif ($Libmpv -eq 'Preinstalled') {
        Write-Host 'This build bundled the preinstalled Windows libmpv DLL from third_party/libmpv/windows-x86_64/.'
    } else {
        Write-Host 'This build does not distribute libmpv. Preview requires a compatible runtime supplied through RESUBWINNY_LIBMPV.'
    }
} finally {
    Pop-Location
}
