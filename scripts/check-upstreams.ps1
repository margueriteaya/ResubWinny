param(
    [switch]$Online,
    [switch]$FailOnUpdate,
    [switch]$RequireRuntime,
    [string]$LibmpvReceipt
)

$ErrorActionPreference = 'Stop'
$repositoryRoot = Split-Path -Parent $PSScriptRoot
$manifestPath = Join-Path $repositoryRoot 'third_party\versions.json'
$manifest = Get-Content -Raw -LiteralPath $manifestPath | ConvertFrom-Json
$dependencies = $manifest.dependencies
$updatesAvailable = $false

$hasReceipt = $PSBoundParameters.ContainsKey('LibmpvReceipt')
$receipt = $null
if ($hasReceipt) {
    if ([string]::IsNullOrWhiteSpace($LibmpvReceipt)) {
        throw '-LibmpvReceipt cannot be empty or whitespace.'
    }
    $resolvedReceiptPath = [IO.Path]::GetFullPath($LibmpvReceipt, (Get-Location).Path)
    if (-not (Test-Path -LiteralPath $resolvedReceiptPath -PathType Leaf)) {
        throw "libmpv receipt file does not exist: $resolvedReceiptPath"
    }
    $receipt = Get-Content -Raw -LiteralPath $resolvedReceiptPath | ConvertFrom-Json
    if ($null -eq $receipt -or
        ($receipt.schemaVersion -isnot [int] -and $receipt.schemaVersion -isnot [long]) -or
        $receipt.schemaVersion -ne 1) {
        throw "Unsupported libmpv SOURCE-RECEIPT schema: $($receipt.schemaVersion)"
    }
    if ($null -eq $receipt.binary -or $null -eq $receipt.provenance) {
        throw 'libmpv SOURCE-RECEIPT.json is missing required sections (binary, provenance).'
    }
    if ($receipt.binary.dll -cne 'libmpv-2.dll' -or
        $receipt.binary.importLibrary -cne 'libmpv.dll.a') {
        throw 'libmpv receipt binary names must be libmpv-2.dll and libmpv.dll.a.'
    }
    if ([string]$receipt.binary.dllSha256 -cnotmatch '^[0-9A-F]{64}$' -or
        [string]$receipt.binary.importLibrarySha256 -cnotmatch '^[0-9A-F]{64}$') {
        throw 'libmpv receipt binary SHA-256 hashes must be 64-character uppercase hexadecimal strings.'
    }

    $libmpvPins = $dependencies.libmpvWindowsX86_64
    if ($null -eq $libmpvPins) {
        throw 'third_party/versions.json is missing dependencies.libmpvWindowsX86_64.'
    }
    foreach ($field in @('releaseTag', 'releaseTagCommit', 'buildRecipeCommit', 'toolchainBaseCommit', 'mpvCommit', 'ffmpegCommit')) {
        $expectedField = switch ($field) {
            'releaseTag' { 'buildTag' }
            'toolchainBaseCommit' { 'toolchainCommit' }
            default { $field }
        }
        $actualValue = [string]$receipt.provenance.$field
        $expectedValue = [string]$libmpvPins.$expectedField
        if ([string]::IsNullOrWhiteSpace($actualValue) -or [string]::IsNullOrWhiteSpace($expectedValue)) {
            throw "libmpv receipt provenance $field or third_party/versions.json $expectedField is empty."
        }
        if ($actualValue -cne $expectedValue) {
            throw "libmpv receipt provenance $field mismatch. Expected $expectedValue, found $actualValue."
        }
    }
    Write-Host "[ok] libmpv receipt recipe pins match third_party/versions.json: $resolvedReceiptPath"
}

function Assert-Equal {
    param(
        [string]$Label,
        [string]$Actual,
        [string]$Expected
    )

    if ($Actual -cne $Expected) {
        throw "$Label mismatch. Expected $Expected, found $Actual."
    }
    Write-Host "[ok] ${Label}: $Actual"
}

function Get-RemoteHead {
    param([string]$Url)

    $line = git ls-remote $Url HEAD
    if ($LASTEXITCODE -ne 0 -or -not $line) {
        throw "Could not query upstream HEAD: $Url"
    }
    return ($line -split '\s+')[0]
}

function Get-TrackedSourceEntries([string]$Repository, [string]$Root) {
    $relativeRoot = [IO.Path]::GetRelativePath($Repository, $Root).Replace('\', '/')
    $prefix = "$relativeRoot/"
    [string[]]$trackedPaths = @(& git -C $Repository -c core.quotePath=false ls-files -- $relativeRoot)
    if ($LASTEXITCODE -ne 0) {
        throw "Could not list tracked vendored source files: $Root"
    }
    [string[]]$entries = @($trackedPaths | ForEach-Object {
        if (-not $_.StartsWith($prefix, [StringComparison]::Ordinal)) {
            throw "Tracked source path is outside its requested directory: $_"
        }
        $_.Substring($prefix.Length)
    })
    if ($entries.Count -eq 0) {
        throw "Source snapshot has no tracked files: $Root"
    }
    return $entries
}

function Get-SourceSnapshotHash([string]$Directory) {
    $root = (Resolve-Path -LiteralPath $Directory).Path
    $repository = (& git -C $root rev-parse --show-toplevel).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $repository) {
        throw "Could not locate the repository containing $Directory."
    }
    $relativeRoot = [IO.Path]::GetRelativePath($repository, $root).Replace('\', '/')
    [string[]]$entries = @(Get-TrackedSourceEntries $repository $root)
    [Array]::Sort($entries, [StringComparer]::Ordinal)
    $hash = [Security.Cryptography.IncrementalHash]::CreateHash(
        [Security.Cryptography.HashAlgorithmName]::SHA256
    )
    try {
        $entries | ForEach-Object {
                $relative = $_
                $repositoryRelative = "$relativeRoot/$relative"
                $fullPath = Join-Path $root $relative
                $object = (& git -C $repository hash-object --filters "--path=$repositoryRelative" -- $fullPath).Trim()
                if ($LASTEXITCODE -ne 0 -or -not $object) {
                    throw "Could not hash vendored source file: $fullPath"
                }
                $hash.AppendData([Text.Encoding]::UTF8.GetBytes($relative))
                $hash.AppendData([byte[]]@(0))
                $hash.AppendData([Text.Encoding]::ASCII.GetBytes($object))
            }
        return [Convert]::ToHexString($hash.GetHashAndReset())
    } finally {
        $hash.Dispose()
    }
}

function Get-SourceContentHash([string]$Directory) {
    $root = (Resolve-Path -LiteralPath $Directory).Path
    $repository = (& git -C $root rev-parse --show-toplevel).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $repository) {
        throw "Could not locate the repository containing $Directory."
    }
    $relativeRoot = [IO.Path]::GetRelativePath($repository, $root).Replace('\', '/')
    [string[]]$entries = @(Get-TrackedSourceEntries $repository $root | Sort-Object)
    $hash = [Security.Cryptography.IncrementalHash]::CreateHash(
        [Security.Cryptography.HashAlgorithmName]::SHA256
    )
    try {
        $entries | ForEach-Object {
                $relative = $_
                $fullPath = Join-Path $root $relative
                $repositoryRelative = "$relativeRoot/$relative"
                $object = (& git -C $repository hash-object --filters "--path=$repositoryRelative" -- $fullPath).Trim()
                if ($LASTEXITCODE -ne 0 -or -not $object) {
                    throw "Could not hash vendored source file: $fullPath"
                }
                $objectSize = (& git -C $repository cat-file -s $object).Trim()
                if ($LASTEXITCODE -ne 0 -or $objectSize -notmatch '^\d+$') {
                    throw "Could not read normalized vendored source size: $fullPath"
                }
                $hash.AppendData([Text.Encoding]::UTF8.GetBytes($relative))
                $hash.AppendData([byte[]]@(0))
                $hash.AppendData([BitConverter]::GetBytes([Int64]$objectSize))
                $hash.AppendData([Text.Encoding]::ASCII.GetBytes($object))
            }
        return [Convert]::ToHexString($hash.GetHashAndReset())
    } finally {
        $hash.Dispose()
    }
}

$libaribcaptionPath = Join-Path $repositoryRoot 'third_party\libaribcaption'
$libaribcaptionGit = Join-Path $libaribcaptionPath '.git'
if (Test-Path -LiteralPath $libaribcaptionGit) {
    $localCommit = git -C $libaribcaptionPath rev-parse HEAD
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not read the vendored libaribcaption commit.'
    }
    Assert-Equal 'libaribcaption vendored commit' $localCommit $dependencies.libaribcaption.commit
} else {
    Write-Host '[info] libaribcaption is a source snapshot; manifest commit is authoritative.'
}
$libaribcaptionSnapshotHash = Get-SourceSnapshotHash $libaribcaptionPath
Assert-Equal 'libaribcaption source snapshot SHA-256' `
    $libaribcaptionSnapshotHash `
    $dependencies.libaribcaption.sourceSnapshotSha256

foreach ($name in @('libaribcaption', 'libaribtlv', 'zlib')) {
    $path = Join-Path $repositoryRoot "third_party\$name"
    $metadata = $dependencies.$name
    Assert-Equal "$name source snapshot SHA-256" `
        (Get-SourceSnapshotHash $path) `
        $metadata.sourceSnapshotSha256
    Assert-Equal "$name source content SHA-256" `
        (Get-SourceContentHash $path) `
        $metadata.sourceContentSha256
}

$expectedDllHash = if ($hasReceipt) { [string]$receipt.binary.dllSha256 } else { [string]$dependencies.libmpvWindowsX86_64.dllSha256 }
$expectedImportHash = if ($hasReceipt) { [string]$receipt.binary.importLibrarySha256 } else { [string]$dependencies.libmpvWindowsX86_64.importLibrarySha256 }
$libmpvPath = Join-Path $repositoryRoot 'third_party\libmpv\windows-x86_64\libmpv-2.dll'
if (-not (Test-Path -LiteralPath $libmpvPath -PathType Leaf)) {
    if ($RequireRuntime) {
        if ($hasReceipt) {
            throw 'Windows libmpv is not installed. Copy the candidate libmpv-2.dll and libmpv.dll.a matching the receipt into third_party/libmpv/windows-x86_64/ first.'
        }
        throw 'Windows libmpv is not installed. Run scripts/setup-libmpv.ps1 first.'
    }
    Write-Host '[skip] Windows libmpv runtime is not installed; pinned metadata remains available.'
} else {
    $libmpvHash = (Get-FileHash -LiteralPath $libmpvPath -Algorithm SHA256).Hash
    Assert-Equal 'libmpv-2.dll SHA-256' $libmpvHash $expectedDllHash

    $importLibraryPath = Join-Path $repositoryRoot 'third_party\libmpv\windows-x86_64\libmpv.dll.a'
    if (-not (Test-Path -LiteralPath $importLibraryPath -PathType Leaf)) {
        if ($hasReceipt) {
            throw 'The libmpv DLL is installed without its candidate import library (libmpv.dll.a) matching the receipt.'
        }
        throw 'The libmpv DLL is installed without its pinned import library.'
    }
    $importLibraryHash = (Get-FileHash -LiteralPath $importLibraryPath -Algorithm SHA256).Hash
    Assert-Equal 'libmpv import library SHA-256' $importLibraryHash $expectedImportHash
}

$fontPath = Join-Path $repositoryRoot 'third_party\rounded-mplus-1m-arib\rounded-mplus-1m-arib.ttf'
$fontHash = (Get-FileHash -LiteralPath $fontPath -Algorithm SHA256).Hash
Assert-Equal 'Rounded M+ 1m for ARIB SHA-256' $fontHash $dependencies.roundedMplus1mArib.sha256

$libmpvWorkflowPath = Join-Path $repositoryRoot '.github\workflows\libmpv-lgpl.yml'
$libmpvWorkflow = Get-Content -Raw -LiteralPath $libmpvWorkflowPath
foreach ($requiredReference in @('third_party/versions.json', 'buildRecipeCommit', 'toolchainCommit', 'mpvCommit', 'ffmpegCommit')) {
    if (-not $libmpvWorkflow.Contains($requiredReference, [StringComparison]::Ordinal)) {
        throw "libmpv workflow does not read the canonical dependency field: $requiredReference"
    }
}
Write-Host '[ok] libmpv workflow reads its pins from the dependency manifest'

if ($Online) {
    $libaribcaptionHead = Get-RemoteHead $dependencies.libaribcaption.upstream
    if ($libaribcaptionHead -eq $dependencies.libaribcaption.commit) {
        Write-Host "[current] libaribcaption: $libaribcaptionHead"
    } else {
        Write-Host "[update] libaribcaption: $($dependencies.libaribcaption.commit) -> $libaribcaptionHead"
        $updatesAvailable = $true
    }

    $aribb62Head = Get-RemoteHead $dependencies.aribb62Js.upstream
    if ($aribb62Head -eq $dependencies.aribb62Js.reviewedCommit) {
        Write-Host "[current] aribb62.js reference: $aribb62Head"
    } else {
        Write-Host "[review] aribb62.js reference changed: $($dependencies.aribb62Js.reviewedCommit) -> $aribb62Head"
        $updatesAvailable = $true
    }

    foreach ($name in @('libaribtlv', 'zlib')) {
        $metadata = $dependencies.$name
        $head = Get-RemoteHead $metadata.upstream
        if ($head -eq $metadata.commit) {
            Write-Host "[current] ${name}: $head"
        } else {
            Write-Host "[update] ${name}: $($metadata.commit) -> $head"
            $updatesAvailable = $true
        }
    }

    $tagRef = "refs/tags/$($dependencies.libmpvWindowsX86_64.buildTag)"
    $tagLine = git ls-remote $dependencies.libmpvWindowsX86_64.buildUpstream $tagRef
    if ($LASTEXITCODE -ne 0 -or -not $tagLine) {
        throw "Could not verify libmpv build tag $tagRef."
    }
    $tagCommit = ($tagLine -split '\s+')[0]
    Assert-Equal 'libmpv release tag commit' $tagCommit $dependencies.libmpvWindowsX86_64.releaseTagCommit

    $buildRecipeHead = Get-RemoteHead $dependencies.libmpvWindowsX86_64.buildUpstream
    if ($buildRecipeHead -eq $dependencies.libmpvWindowsX86_64.buildRecipeCommit) {
        Write-Host "[current] libmpv build recipe: $buildRecipeHead"
    } else {
        Write-Host "[info] libmpv build recipe is pinned: $($dependencies.libmpvWindowsX86_64.buildRecipeCommit); current HEAD is $buildRecipeHead"
    }

    $toolchainHead = Get-RemoteHead $dependencies.libmpvWindowsX86_64.toolchainUpstream
    if ($toolchainHead -eq $dependencies.libmpvWindowsX86_64.toolchainCommit) {
        Write-Host "[current] libmpv toolchain: $toolchainHead"
    } else {
        Write-Host "[info] libmpv toolchain is pinned: $($dependencies.libmpvWindowsX86_64.toolchainCommit); current HEAD is $toolchainHead"
    }
}

if ($updatesAvailable -and $FailOnUpdate) {
    throw 'One or more upstream updates require maintainer review.'
}

if ($updatesAvailable) {
    Write-Host 'Upstream changes are available. Review is required; nothing was updated automatically.'
} else {
    Write-Host 'Pinned third-party dependencies are current for the checks performed.'
}
