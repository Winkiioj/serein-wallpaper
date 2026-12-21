# Build only the isolated, short-lived Steam helper. All caches are workspace local.
param([switch]$Offline,[switch]$RestoreOnly)
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
Set-Location -LiteralPath $root
$local = "$root\.local"
$src = "$local\workshop-src"
$env:DOTNET_ROOT = "$local\dotnet"
$env:DOTNET_CLI_HOME = "$local\dotnet-home"
$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'
$env:DOTNET_NOLOGO = '1'
$env:DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE = '1'
$env:DOTNET_GENERATE_ASPNET_CERTIFICATE = 'false'
$env:DOTNET_MULTILEVEL_LOOKUP = '0'
$env:NUGET_PACKAGES = "$local\nuget\packages"
$env:NUGET_HTTP_CACHE_PATH = "$local\nuget\http"
$env:NUGET_PLUGINS_CACHE_PATH = "$local\nuget\plugins"
$env:NUGET_SCRATCH = "$local\nuget\scratch"
$env:APPDATA = "$local\dotnet-home\roaming"
$env:LOCALAPPDATA = "$local\dotnet-home\local"
$env:USERPROFILE = "$local\dotnet-home"
$env:TEMP = $env:TMP = "$local\tmp"
foreach ($path in @($src,"$local\downloads",$env:DOTNET_ROOT,$env:TEMP,$env:DOTNET_CLI_HOME,$env:APPDATA,$env:LOCALAPPDATA)) {
    New-Item -ItemType Directory -Path $path -Force | Out-Null
}
function Get-WorkshopSource([string]$name,[string]$url,[string]$hash,[string]$algorithm) {
    $file = "$local\downloads\$name"
    if (!(Test-Path -LiteralPath $file) -or (Get-FileHash -LiteralPath $file -Algorithm $algorithm).Hash -ne $hash) {
        if ($Offline) { throw "Missing or invalid $name" }
        curl.exe --fail --location --show-error --silent --retry 3 --max-time 1200 $url -o "$file.partial"
        if ($LASTEXITCODE -or (Get-FileHash -LiteralPath "$file.partial" -Algorithm $algorithm).Hash -ne $hash) {throw "Cannot verify $name"}
        Move-Item -LiteralPath "$file.partial" -Destination $file -Force
    }
    return $file
}
$dotnet = "$env:DOTNET_ROOT\dotnet.exe"
if (!(Test-Path -LiteralPath "$env:DOTNET_ROOT\sdk\10.0.405\dotnet.dll")) {
    $sdk = Get-WorkshopSource 'dotnet-sdk-10.0.405-win-x64.zip' 'https://dotnetcli.blob.core.windows.net/dotnet/Sdk/10.0.405/dotnet-sdk-10.0.405-win-x64.zip' '0f6f74b00a3a610520f722ae54ef00fdd5039df797eae23f42ed705a0d7d156759ca4aedbf888f5039d60d75e9a547e330e03e3f73a567a06c519fb09237c282' 'SHA512'
    tar.exe xf $sdk -C $env:DOTNET_ROOT
    if ($LASTEXITCODE) { throw 'Unable to extract .NET SDK' }
}
$archive = Get-WorkshopSource 'dd-src.zip' 'https://codeload.github.com/SteamRE/DepotDownloader/zip/refs/tags/DepotDownloader_3.4.0' '3BD1259CE6A26BCF0E61450E48FFD8BD5E455EAE904CC4E2340A6D7773E7A5D0' 'SHA256'
$original = "$local\depot-original"
New-Item -ItemType Directory -Force -Path $original | Out-Null
tar.exe xf $archive --strip-components 1 -C $original
if ($LASTEXITCODE) {throw 'DepotDownloader source extraction failed'}
Copy-Item -LiteralPath "$original\LICENSE" -Destination $src -Force
$files = @('Steam3Session','ContentDownloader','CDNClientPool','HttpClientFactory','ConsoleAuthenticator','DepotConfigStore','DownloadConfig','ProtoManifest','Util')
foreach ($file in $files) {
    $code = [IO.File]::ReadAllText("$original\DepotDownloader\$file.cs")
    if ($file -eq 'Steam3Session') {
        $start = $code.IndexOf('private static void DisplayQrCode')
        if ($start -lt 0) { throw 'Unexpected DepotDownloader QR interface' }
        $code = $code.Substring(0,$start) + 'private static void DisplayQrCode(string challengeUrl) => Workshop.Qr(challengeUrl);' + "`n    }`n}`n"
        $code = $code.Replace('readonly PublishedFile steamPublishedFile;', 'internal readonly PublishedFile steamPublishedFile;')
        $code = $code.Replace('.WithHttpClientFactory(HttpClientFactory.CreateHttpClient)', '.WithProtocolTypes(ProtocolTypes.WebSocket)')
        $code = $code.Replace('DeviceFriendlyName = nameof(DepotDownloader)', 'DeviceFriendlyName = "Serein - DepotDownloader"')
        $code = $code.Replace('if (isSteamGuard || is2FA || isAccessToken)', 'if (isSteamGuard || is2FA) { Workshop.Fail("expired"); return; } if (isAccessToken)')
    }
    if ($file -eq 'ContentDownloader') {
        $code = $code.Replace('private static Steam3Session steam3;', 'internal static Steam3Session steam3;')
        $start = $code.IndexOf('if (!await AccountHasAccess(appId, appId))')
        $end = $code.IndexOf('var hasSpecificDepots', $start)
        $code = $code.Substring(0,$start) + 'if (!await AccountHasAccess(appId, appId)) { Workshop.Fail("license"); return; }' + "`n            " + $code.Substring($end)
        $code = $code.Replace('var filesAfterExclusions = newManifest.Files', 'Workshop.ValidateManifest(newManifest); var filesAfterExclusions = newManifest.Files')
        $code = $code.Replace('var fileFinalPath = Path.Combine(depot.InstallDir, existingFileName);','Workshop.ValidatePath(existingFileName); var fileFinalPath = Path.Combine(depot.InstallDir, existingFileName);')
        $code = $code.Replace('await DownloadSteam3Async(infos).ConfigureAwait(false);','if (infos.Count == 0) { Workshop.Fail("unavailable"); return; } await DownloadSteam3Async(infos).ConfigureAwait(false);')
    }
    if ($file -eq 'DepotConfigStore') {
        # Publish counters only after the entire compressed file has closed.
        $code = $code.Replace('using var fs = File.Open(Instance.FileName, FileMode.Create);', 'var next = Instance.FileName + ".new"; { using var fs = File.Open(next, FileMode.Create);')
        $code = $code.Replace('Serializer.Serialize(ds, Instance);', 'Serializer.Serialize(ds, Instance); } File.Move(next, Instance.FileName, true);')
    }
    if ($file -in @('Steam3Session','ContentDownloader','DepotConfigStore')) {
        $code = "// Modified for Serein on 2026-12-20. QR IPC, workshop validation, account restrictions and local session management.`n" + $code
    }
    [IO.File]::WriteAllText("$src\$file.cs",$code,[Text.UTF8Encoding]::new($false))
}
Copy-Item -LiteralPath "$PSScriptRoot\Workshop.csproj" -Destination $src -Force
Get-ChildItem -Path "$PSScriptRoot\*.cs" | Copy-Item -Destination $src -Force
$lock = "$PSScriptRoot\packages.lock.json"
$flags = @()
if (Test-Path -LiteralPath $lock) {
    Copy-Item -LiteralPath $lock -Destination $src -Force
    $flags += '--locked-mode'
}
$source = if($Offline){$env:NUGET_PACKAGES}else{'https://api.nuget.org/v3/index.json'}
[IO.File]::WriteAllText("$local\NuGet.Config",'<configuration><packageSources><clear /></packageSources></configuration>')
& $dotnet restore "$src\Workshop.csproj" --configfile "$local\NuGet.Config" --source $source -p:NuGetAudit=false --disable-build-servers @flags
if ($LASTEXITCODE) { throw 'Workshop dependency restore failed' }
if (!(Test-Path -LiteralPath $lock)) {Copy-Item -LiteralPath "$src\packages.lock.json" -Destination $lock}
if ($RestoreOnly) {return}
$out = "$root\target\workshop"
& $dotnet publish "$src\Workshop.csproj" -c Release --no-restore --disable-build-servers -o $out
if ($LASTEXITCODE) {throw 'Workshop build failed'}
Copy-Item -LiteralPath "$src\LICENSE","$env:DOTNET_ROOT\LICENSE.txt","$env:DOTNET_ROOT\ThirdPartyNotices.txt" -Destination $out -Force
$notices = [Text.StringBuilder]::new()
[void]$notices.AppendLine('Serein.Workshop | Modified SteamRE/DepotDownloader 3.4.0 | GPL-2.0 | see LICENSE and source.zip')
[void]$notices.AppendLine('Rebuild the included sources with .NET SDK 10.0.405 using dotnet publish Workshop.csproj -c Release')
[void]$notices.AppendLine('SteamKit2 3.5.0 | https://github.com/SteamRE/SteamKit/tree/3.5.0')
foreach ($name in @('license.txt','3rd party.txt')) {
    [void]$notices.AppendLine([IO.File]::ReadAllText("$env:NUGET_PACKAGES\steamkit2\3.5.0\$name"))
}
[void]$notices.AppendLine('QRCoder 1.7.0 | Copyright (c) 2013-2025 Raffael Herrmann and 2024-2025 Shane Krueger | MIT')
[void]$notices.AppendLine('ZstdSharp.Port 0.8.8 | Copyright Oleg Stepanischev 2026 | MIT')
[void]$notices.AppendLine([IO.File]::ReadAllText("$env:NUGET_PACKAGES\microsoft.netcore.app.runtime.win-x64\10.0.16\LICENSE.TXT"))
[void]$notices.AppendLine('protobuf-net and protobuf-net.Core 3.4.30 | Marc Gravell | Apache-2.0')
$apache = Get-ChildItem -Path "$local\cargo\registry\src\*\serde-*\LICENSE-APACHE" -File | Select-Object -First 1
if (!$apache) {throw 'Run build.ps1 -Task Check to populate local licenses'}
[void]$notices.AppendLine([IO.File]::ReadAllText($apache.FullName))
[IO.File]::WriteAllText("$out\notices.txt",$notices.ToString(),[Text.UTF8Encoding]::new($false))
$names = @(Get-ChildItem -Path "$src\*.cs" | Select-Object -ExpandProperty Name)
tar.exe -a -cf "$out\source.zip" -C $src Workshop.csproj packages.lock.json LICENSE @names
if ($LASTEXITCODE) {throw 'Cannot package workshop source'}
