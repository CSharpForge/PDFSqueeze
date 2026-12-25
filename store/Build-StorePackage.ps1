<#
.SYNOPSIS
  Packs the Release build into an MSIX package for the Microsoft Store.

.DESCRIPTION
  Copies the build output and the Store logos into a staging folder, writes
  AppxManifest.xml from AppxManifest.template.xml, indexes the logo sizes with
  MakePri.exe, and runs MakeAppx.exe (both from the Windows SDK).

  With one architecture the result is an .msix. With several, one package is made for
  each and they are combined into an .msixbundle. Once a bundle has been published, the
  Store only accepts bundles for that app.

  The package is left unsigned: the Store signs MSIX packages itself.

.EXAMPLE
  ./store/Build-StorePackage.ps1 -BuildOutput artifacts/store/win-x64 -Version 1.2.3.0 `
    -IdentityName 12345Contoso.MyApp -Publisher "CN=..." `
    -PublisherDisplayName "Contoso" -DisplayName "My App"
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $BuildOutput,
    [Parameter(Mandatory)] [string] $Version,
    [string] $IdentityName,
    [string] $Publisher,
    [string] $PublisherDisplayName,
    [string] $DisplayName,
    [ValidateSet('x64', 'x86', 'arm64', 'neutral')] [string[]] $Arch = @('x64'),
    # Without an extension: .msix or .msixbundle is added.
    [string] $OutFile = 'store-out/PDFSqueeze'
)

$ErrorActionPreference = 'Stop'

foreach ($name in 'IdentityName', 'Publisher', 'PublisherDisplayName', 'DisplayName') {
    if ([string]::IsNullOrWhiteSpace((Get-Variable $name -ValueOnly))) {
        throw "$name is empty. Set the matching STORE_* repository variable (see the README)."
    }
}

# The Store needs four numeric parts, and the last one must be 0.
if ($Version -notmatch '^\d+\.\d+\.\d+\.0$') {
    throw "Version '$Version' must look like 1.2.3.0 (the last part must be 0 for the Store)."
}

function Get-SdkTool([string] $name) {
    # Newest version in the Windows SDK (preinstalled on GitHub's windows runners).
    $tool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\$name" -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Parent.Name -match '^\d+(\.\d+){3}$' } |
        Sort-Object { [version] $_.Directory.Parent.Name } -Descending |
        Select-Object -First 1
    if (-not $tool) { throw "$name not found. Install the Windows 10/11 SDK." }
    $tool.FullName
}

function Invoke-Tool([string] $path, [string[]] $arguments) {
    & $path @arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path $path -Leaf) failed with exit code $LASTEXITCODE" }
}

function ConvertTo-XmlText([string] $s) { [Security.SecurityElement]::Escape($s) }

$makeAppx = Get-SdkTool 'makeappx.exe'
$makePri  = Get-SdkTool 'makepri.exe'
$storeDir = $PSScriptRoot
$outBase  = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutFile)
$work     = Join-Path ([IO.Path]::GetTempPath()) ("msix-" + [Guid]::NewGuid())
$packages = Join-Path $work 'packages'
New-Item -ItemType Directory -Path $packages -Force | Out-Null
New-Item -ItemType Directory -Path (Split-Path $outBase) -Force | Out-Null

try {
    # Index every logo size into one resources.pri. The <packaging> section would split
    # them into separate resource packages, so it is removed.
    $priConfig = Join-Path $work 'priconfig.xml'
    Invoke-Tool $makePri @('createconfig', '/cf', $priConfig, '/dq', 'en-US', '/pv', '10.0.0', '/o')
    [xml] $config = Get-Content -Raw $priConfig
    $packaging = $config.resources.SelectSingleNode('packaging')
    if ($packaging) { [void] $config.resources.RemoveChild($packaging) }
    $config.Save($priConfig)

    foreach ($architecture in $Arch) {
        $staging = Join-Path $work "staging-$architecture"
        New-Item -ItemType Directory -Path $staging | Out-Null

        # App files (no debug symbols or XML docs).
        Copy-Item -Path (Join-Path $BuildOutput '*') -Destination $staging -Recurse `
            -Exclude '*.pdb', '*.xml', '*.vshost.*'
        Copy-Item -Path (Join-Path $storeDir 'Assets') -Destination $staging -Recurse

        $manifest = Get-Content -Raw (Join-Path $storeDir 'AppxManifest.template.xml')
        $values = [ordered]@{
            '{{IDENTITY_NAME}}'          = ConvertTo-XmlText $IdentityName
            '{{PUBLISHER}}'              = ConvertTo-XmlText $Publisher
            '{{PUBLISHER_DISPLAY_NAME}}' = ConvertTo-XmlText $PublisherDisplayName
            '{{DISPLAY_NAME}}'           = ConvertTo-XmlText $DisplayName
            '{{VERSION}}'                = $Version
            '{{ARCH}}'                   = $architecture
        }
        foreach ($key in $values.Keys) { $manifest = $manifest.Replace($key, $values[$key]) }
        if ($manifest -match '\{\{[A-Z_]+\}\}') { throw "Unfilled value in manifest: $($Matches[0])" }
        [xml] $manifest | Out-Null   # fails here if the XML is broken
        $manifestPath = Join-Path $staging 'AppxManifest.xml'
        Set-Content -Path $manifestPath -Value $manifest -Encoding UTF8

        Invoke-Tool $makePri @('new', '/pr', $staging, '/cf', $priConfig, '/mn', $manifestPath,
            '/of', (Join-Path $staging 'resources.pri'), '/o')
        Invoke-Tool $makeAppx @('pack', '/d', $staging, '/p', (Join-Path $packages "$architecture.msix"), '/o', '/h', 'SHA256')
    }

    if ($Arch.Count -eq 1) {
        $outPath = "$outBase.msix"
        Copy-Item (Join-Path $packages "$($Arch[0]).msix") $outPath -Force
    }
    else {
        $outPath = "$outBase.msixbundle"
        # Without /bv, MakeAppx uses today's date as the bundle version.
        Invoke-Tool $makeAppx @('bundle', '/d', $packages, '/p', $outPath, '/bv', $Version, '/o')
    }

    Write-Host "Created $outPath"
    if ($env:GITHUB_OUTPUT) { "msix=$outPath" | Out-File -FilePath $env:GITHUB_OUTPUT -Append -Encoding utf8 }
}
finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
