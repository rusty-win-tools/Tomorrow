#Requires -Version 7.3
param(
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z][A-Za-z0-9]+$')][string]$App,
    [Parameter(Mandatory)][ValidatePattern('^[1-9][0-9]*\.[0-9]+\.[0-9]+$')][string]$Version,
    [string]$Directory = (Join-Path $PSScriptRoot '..\dist'),
    [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$Directory = (Resolve-Path -LiteralPath $Directory).Path
if ([version]$Version -lt [version]'1.1.1') {
    throw 'Use Tomorrow 1.1.1 or newer for packaged startup support.'
}
$packageVersion = "$Version.0"
$minVersion = '10.0.17763.0'
if ($ValidateOnly) {
    $identity = "PackagingTest.$App"
    $publisher = 'CN=Packaging Test'
    $publisherName = 'Packaging Test'
    $displayName = $App
} else {
    $identity = $env:STORE_PACKAGE_NAME
    $publisher = $env:STORE_PUBLISHER
    $publisherName = $env:STORE_PUBLISHER_DISPLAY_NAME
    $displayName = $env:STORE_DISPLAY_NAME
    foreach ($value in $identity, $publisher, $publisherName, $displayName) {
        if ([string]::IsNullOrWhiteSpace($value)) {
            throw 'Set all four Partner Center identity variables listed in store/README.md.'
        }
    }
    if ($identity -like 'PackagingTest.*' -or $publisher -eq 'CN=Packaging Test') {
        throw 'A test identity cannot be used for a submission.'
    }
}

$sdk = Get-ChildItem -LiteralPath "${env:ProgramFiles(x86)}\Windows Kits\10\bin" -Directory |
    Where-Object { $_.Name -match '^10\.\d+\.\d+\.\d+$' -and (Test-Path "$_\x64\makeappx.exe") } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (!$sdk) { throw 'Install the Windows SDK with MakeAppx.' }
$makeAppx = Join-Path $sdk.FullName 'x64\makeappx.exe'

function Expand-Application($archive, $layout, $machine) {
    $binary = Join-Path $layout "$App.exe"
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $expected = "$App.exe", 'README.md', 'docs/images/banner.svg', 'docs/images/icon.svg'
        if (Compare-Object $expected $zip.Entries.FullName -CaseSensitive) {
            throw "Unexpected contents in $archive"
        }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry("$App.exe"), $binary)
    } finally { $zip.Dispose() }
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($binary))
    try {
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
            throw "Wrong executable architecture in $archive"
        }
    } finally { $reader.Dispose() }
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($binary)
    if ($info.ProductName -cne $App -or $info.FileVersion -cne $Version -or $info.ProductVersion -cne $Version) {
        throw "Expected $App $Version in $archive; found $($info.ProductName) $($info.FileVersion)."
    }
}

function Write-Manifest($layout, $arch) {
    $name = [Security.SecurityElement]::Escape($displayName)
    $company = [Security.SecurityElement]::Escape($publisherName)
    $subject = [Security.SecurityElement]::Escape($publisher)
    $packageName = [Security.SecurityElement]::Escape($identity)
    @"
<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
         xmlns:uap5="http://schemas.microsoft.com/appx/manifest/uap/windows10/5"
         xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
         IgnorableNamespaces="uap uap5 uap10 rescap">
  <Identity Name="$packageName" Publisher="$subject" Version="$packageVersion" ProcessorArchitecture="$arch"/>
  <Properties>
    <DisplayName>$name</DisplayName>
    <PublisherDisplayName>$company</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
  </Properties>
  <Resources><Resource Language="en-US"/></Resources>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="$minVersion" MaxVersionTested="10.0.26100.0"/>
  </Dependencies>
  <Applications>
    <Application Id="App" Executable="$App.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="$name" Description="$name" BackgroundColor="transparent"
          Square44x44Logo="Assets\Square44x44Logo.png" Square150x150Logo="Assets\Square150x150Logo.png"/>
      <Extensions>
        <uap5:Extension Category="windows.startupTask" Executable="$App.exe"
                        EntryPoint="Windows.FullTrustApplication" uap10:Parameters="--startup">
          <uap5:StartupTask TaskId="TomorrowStartup" Enabled="false" DisplayName="$name"/>
        </uap5:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities><rescap:Capability Name="runFullTrust"/></Capabilities>
</Package>
"@ | Set-Content -LiteralPath (Join-Path $layout 'AppxManifest.xml') -Encoding utf8
}

function Test-StartupTask($path) {
    $zip = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        $reader = [IO.StreamReader]::new($zip.GetEntry('AppxManifest.xml').Open())
        try { $xml = [xml]$reader.ReadToEnd() } finally { $reader.Dispose() }
    } finally { $zip.Dispose() }
    $extensions = @($xml.Package.Applications.Application.Extensions.Extension |
        Where-Object Category -ceq 'windows.startupTask')
    $uap5 = 'http://schemas.microsoft.com/appx/manifest/uap/windows10/5'
    $uap10 = 'http://schemas.microsoft.com/appx/manifest/uap/windows10/10'
    if ($extensions.Count -ne 1 -or $extensions[0].NamespaceURI -cne $uap5 -or
        $extensions[0].Executable -cne "$App.exe" -or $extensions[0].EntryPoint -cne 'Windows.FullTrustApplication' -or
        $extensions[0].GetAttribute('Parameters', $uap10) -cne '--startup') {
        throw "Invalid packaged startup extension in $path."
    }
    $tasks = @($extensions[0].StartupTask)
    if ($tasks.Count -ne 1 -or $tasks[0].NamespaceURI -cne $uap5 -or
        $tasks[0].TaskId -cne 'TomorrowStartup' -or $tasks[0].Enabled -cne 'false' -or
        $tasks[0].DisplayName -cne $displayName) {
        throw "Expected one disabled Tomorrow startup task in $path."
    }
}

function Test-Bundle($path, $packages) {
    $zip = [IO.Compression.ZipFile]::OpenRead($path)
    try {
        $reader = [IO.StreamReader]::new($zip.GetEntry('AppxMetadata/AppxBundleManifest.xml').Open())
        try { $manifest = ([xml]$reader.ReadToEnd()).Bundle } finally { $reader.Dispose() }
        $items = @($manifest.Packages.Package | Where-Object Type -eq 'application')
        if ($manifest.Identity.Name -cne $identity -or $manifest.Identity.Publisher -cne $publisher -or
            $manifest.Identity.Version -cne $packageVersion -or $items.Count -ne 2) {
            throw 'Unexpected MSIX bundle identity, version or application count.'
        }
        foreach ($arch in 'x64', 'arm64') {
            $item = @($items | Where-Object Architecture -eq $arch)
            if ($item.Count -ne 1 -or $item[0].Version -cne $packageVersion) { throw "Invalid $arch package." }
            $stream = $zip.GetEntry($item[0].FileName).Open()
            try {
                $source = Join-Path $packages "$App-$arch.msix"
                if ((Get-FileHash -InputStream $stream).Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
                    throw "Bundled $arch package differs from the validated input."
                }
                Test-StartupTask $source
            } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
}

$work = [IO.Directory]::CreateTempSubdirectory('windows-msix-')
try {
    $packages = (New-Item -ItemType Directory -Path "$($work.FullName)\packages").FullName
    $machines = @{ x64 = 0x8664; arm64 = 0xaa64 }
    foreach ($arch in 'x64', 'arm64') {
        $layout = (New-Item -ItemType Directory -Path "$($work.FullName)\$arch").FullName
        Expand-Application "$Directory\$App-windows-$arch.zip" $layout $machines[$arch]
        Copy-Item -LiteralPath "$PSScriptRoot\Assets" -Destination $layout -Recurse
        Write-Manifest $layout $arch
        & $makeAppx pack /d $layout /p "$packages\$App-$arch.msix" /o | Out-Host
    }
    $bundle = "$($work.FullName)\$App-$Version.msixbundle"
    & $makeAppx bundle /d $packages /p $bundle /bv $packageVersion /o | Out-Host
    Test-Bundle $bundle $packages
    if ($ValidateOnly) {
        Write-Host "Verified $App $packageVersion (x64 + ARM64). Discarding the test bundle."
    } else {
        Move-Item -LiteralPath $bundle -Destination $Directory -Force
        Write-Host "Prepared $Directory\$App-$Version.msixbundle for Partner Center."
    }
} finally {
    $work.Delete($true)
}
