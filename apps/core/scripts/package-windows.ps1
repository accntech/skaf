param(
    [ValidateSet('release', 'debug')]
    [string] $Profile = 'release',
    [switch] $SkipBuild
)

$ErrorActionPreference = 'Stop'

function Invoke-Cargo {
    & cargo @args
    if ($LASTEXITCODE -ne 0) {
        throw "cargo failed with exit code $LASTEXITCODE"
    }
}

if ($env:OS -ne 'Windows_NT') {
    throw 'Windows packaging requires a native Windows build'
}

Push-Location (Join-Path $PSScriptRoot '..')
$staging = $null
try {
    if (-not $SkipBuild -and $env:SKIP_BUILD -ne '1') {
        $flags = @('--desktop-only')
        if ($Profile -eq 'release') {
            $flags += '--release'
        }
        Invoke-Cargo xtask build @flags
    }
    $version = Invoke-Cargo xtask app-version
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    $target = $env:CARGO_TARGET_DIR
    if (-not $target) { $target = $env:CARGO_BUILD_TARGET_DIR }
    if (-not $target) { $target = 'target' }
    $binary = Join-Path $target "$Profile/Skaf.exe"
    $dist = Join-Path (Resolve-Path '../..') 'dist'
    $staging = Join-Path $dist ('.windows-stage-' + [Guid]::NewGuid().ToString('N'))
    $name = "Skaf-$version-windows-$arch"
    $app = Join-Path $staging $name
    New-Item -ItemType Directory -Path $app -Force | Out-Null
    Copy-Item -LiteralPath $binary -Destination (Join-Path $app 'Skaf.exe')
    Invoke-Cargo xtask licenses (Join-Path $app 'licenses')
    $archive = Join-Path $staging "$name.zip"
    Compress-Archive -LiteralPath $app -DestinationPath $archive
    Move-Item -LiteralPath $archive -Destination (Join-Path $dist "$name.zip") -Force
    Write-Output "Packaged Skaf in $dist"
} finally {
    if ($staging -and (Test-Path -LiteralPath $staging)) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
    Pop-Location
}
