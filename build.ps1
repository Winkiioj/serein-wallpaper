[CmdletBinding()]
param(
    [ValidateSet('Build','Test','Verify','Check','Format','Run','Measure','Workshop','TestWorkshop')]
    [string]$Task = 'Build',
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$localDir = Join-Path $PSScriptRoot '.local'
$cache = Join-Path $localDir 'downloads'
$toolsDir = Join-Path $localDir 'tools'
$env:TEMP = $env:TMP = Join-Path $localDir 'tmp'
$env:CARGO_HOME = Join-Path $localDir 'cargo'
$env:RUSTUP_HOME = Join-Path $localDir 'rustup'
$env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target'
$env:CARGO_HTTP_MULTIPLEXING = 'false'
# rustc disables its bundled link libraries if another MinGW gcc is on PATH.
$env:PATH = (($env:PATH -split ';' | Where-Object { $_ -and !(Test-Path -LiteralPath "$_\x86_64-w64-mingw32-gcc.exe") }) -join ';')
$env:PATH = "$toolsDir\bin;$toolsDir\mingw64\bin;$toolsDir\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:PATH"
foreach ($dir in @($cache,$toolsDir,$env:TEMP,$env:CARGO_HOME,$env:RUSTUP_HOME)) {
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
}

function Get-SereinArchive([string]$Name,[string]$Hash,[string[]]$Sources) {
    $dest = Join-Path $cache $Name
    if ((Test-Path -LiteralPath $dest) -and (Get-FileHash -LiteralPath $dest).Hash -eq $Hash) { return $dest }
    if ($Offline) { throw "Missing or invalid cached archive $Name" }
    foreach ($base in $Sources) {
        Write-Host "Downloading $Name"
        curl.exe --fail --location --silent --show-error --retry 2 --connect-timeout 15 --max-time 480 "$base/$Name" --output "$dest.partial"
        if ($LASTEXITCODE -eq 0 -and (Get-FileHash -LiteralPath "$dest.partial").Hash -eq $Hash) {
            Move-Item -LiteralPath "$dest.partial" -Destination $dest -Force
            return $dest
        }
    }
    throw "Could not download and verify $Name"
}

$rust = [ordered]@{
    'rustc' = 'd22d212fae56034ed225dc690816add8c5c66e79ef9b1bf2099487abec7a7e35'
    'rust-std' = '3a0f58898d137dd68c8cfc3533989914420d7f4135cde62fbefec2d9a83058d6'
    'rust-mingw' = '57952de9d26e918229a67875aac81729e18932592af6c21a2de1224594da63a6'
    'cargo' = 'bd14749fe374b07fec634468ca97030abe0fbe881ac5bbee4b526ece1a17d09c'
    'rustfmt' = 'afd648c7ae9855adf942804d8ad41ff31b0d9636e9347c26ea45ea0211400fa2'
    'clippy' = 'ddb7236296386ef5ce56a45e0620d8a70ababc35827dd85d5821bd62b3bcf784'
}
$mingw = [ordered]@{
    'libiconv-1.19.1-1' = '50e915aa36fdbe6c84acc8954e939275609ba051cdb4eeeff3884453c28efde0'
    'libwinpthread-14.0.0.r777.g38da246f8-2' = 'd91352e827624a80a91a11bc164453156ff51ef5628098c33ddb4d5316134d07'
    'gettext-runtime-1.0-1' = 'be68d7f260633284b910c588c6d82ee304a81c8817a686d2cd9df83f872c27af'
    'zlib-1.4-3' = '5b9d8501886814d21a621635c28855737218c21dac97701a71b66e4ae8cd5e7e'
    'zstd-1.6.0-1' = 'a923bc374cafd840cc05d7a35cafe84b3a8623469afe47c847ebc77509f82d7d'
    'binutils-2.47-5' = 'a5e6de675bcd9d47bdb94f555ab6af9589a4c7dc813ab053c1c9c71f4aa03406'
}
$stamp = Join-Path $toolsDir '.serein-1.100.1-v1'
if (!(Test-Path -LiteralPath $stamp) -or !(Test-Path "$toolsDir\bin\rustc.exe") -or !(Test-Path "$toolsDir\mingw64\bin\windres.exe")) {
    foreach ($part in $rust.Keys) {
        $file = Get-SereinArchive "$part-1.100.1-x86_64-pc-windows-gnu.tar.xz" $rust[$part] @('https://static.rust-lang.org/dist/2026-11-27','https://rsproxy.cn/dist/2026-11-27')
        tar.exe xf $file -C $toolsDir --strip-components 2
        if ($LASTEXITCODE) {throw "Failed to unpack $part"}
    }
    foreach ($part in $mingw.Keys) {
        $file = Get-SereinArchive "mingw-w64-x86_64-$part-any.pkg.tar.zst" $mingw[$part] @('https://mirrors.tuna.tsinghua.edu.cn/msys2/mingw/mingw64','https://repo.msys2.org/mingw/mingw64')
        tar.exe xf $file -C $toolsDir 'mingw64/bin/*'
        if ($LASTEXITCODE) {throw "Failed to unpack $part. Use Windows tar with zstd support."}
    }
    New-Item -Path $stamp -ItemType File -Force | Out-Null
}
function Get-SereinWebLoader {
    $loader = Get-ChildItem -Path "$env:CARGO_HOME\registry\src\*\webview2-com-sys-0.39.1\x64\WebView2Loader.dll" -File | Select-Object -First 1
    if (!$loader) {throw 'WebView2Loader.dll not found in Cargo registry'}
    if ((Get-FileHash -LiteralPath $loader.FullName).Hash -ne '86545B66CDB0603BC26B626FB9AD610CB6E71F28D468F5EA66DF23B03DDA96D5') {
        throw 'Unexpected WebView2 loader. Check the SDK and bundled notices.'
    }
    return $loader
}
function Invoke-SereinCargo {
    & "$toolsDir\bin\cargo.exe" @args
    if ($LASTEXITCODE -ne 0) {throw "Cargo failed ($LASTEXITCODE)"}
}
if ($Offline) { $env:CARGO_NET_OFFLINE = 'true' }
if (!(Test-Path "$env:CARGO_HOME\registry\src\*\webview2-com-sys-0.39.1\x64\WebView2Loader.dll")) {
    Invoke-SereinCargo fetch --locked --target x86_64-pc-windows-gnu
}
$loader = Get-SereinWebLoader
$env:Path = "$($loader.Directory.FullName);$env:Path"
function Build-SereinWorkshop {
    $options = @()
    if ($Offline) { $options += '-Offline' }
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\tools\steam\build.ps1" @options
    if ($LASTEXITCODE) {throw 'Workshop helper failed to build'}
}
switch ($Task) {
    'Workshop' { Build-SereinWorkshop }
    'TestWorkshop' {
        Build-SereinWorkshop
        $env:SEREIN_TEST_PUBLIC = '1'
        Invoke-SereinCargo test --locked workshop_live '--' --ignored --nocapture
    }
    'Check' {
        Invoke-SereinCargo fmt --all --check
        Invoke-SereinCargo clippy --locked --all-targets '--' -D warnings
    }
    'Format' { Invoke-SereinCargo fmt --all }
    'Test' { Invoke-SereinCargo test --locked }
    'Measure' { & "$PSScriptRoot\tools\measure.ps1" }
    'Verify' { Invoke-SereinCargo test --locked '--' --include-ignored --test-threads=1 }
    default {
        # Keep the running development copy and its user session untouched.
        if (Get-Process -Name serein -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq "$PSScriptRoot\target\release\serein.exe" }) {
            $env:CARGO_TARGET_DIR = "$PSScriptRoot\target\portable"
        }
        Invoke-SereinCargo build --locked --release
        Build-SereinWorkshop
        New-Item -ItemType Directory -Path 'dist\assets' -Force | Out-Null
        Copy-Item -LiteralPath $loader.FullName -Destination "$env:CARGO_TARGET_DIR\release\WebView2Loader.dll" -Force
        Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR\release\serein.exe" -Destination 'dist\Serein.exe' -Force
        New-Item -ItemType Directory -Path 'dist\steam' -Force | Out-Null
        $steamFiles = @('Serein.Workshop.exe','LICENSE','source.zip','notices.txt','LICENSE.txt','ThirdPartyNotices.txt')
        foreach ($name in $steamFiles) {
            Copy-Item -LiteralPath "target\workshop\$name" -Destination 'dist\steam' -Force
        }
        $packageFiles = @($steamFiles | ForEach-Object { "steam/$_" })
        Copy-Item -LiteralPath $loader.FullName -Destination 'dist\WebView2Loader.dll' -Force
        Copy-Item -LiteralPath 'assets\dusk.mp4','assets\dusk.jpg' -Destination 'dist\assets' -Force
        foreach ($demo in @('orbit','tide')) {
            Copy-Item -LiteralPath "assets\$demo" -Destination 'dist\assets' -Force -Recurse
        }
        foreach ($file in @('README.md','NOTICE.md','LICENSE')) {
            if (Test-Path -LiteralPath $file) {Copy-Item -LiteralPath $file -Destination 'dist' -Force}
        }
        & "$PSScriptRoot\tools\notices.ps1"
        $archive = 'Serein-windows-x64.zip'
        tar.exe -a -cf "dist\$archive" -C dist Serein.exe WebView2Loader.dll assets/dusk.mp4 assets/dusk.jpg assets/tide/project.json assets/tide/tide.jpg assets/tide/scene.json assets/tide/models/lake.json assets/tide/materials/lake.json assets/tide/materials/mask.png assets/orbit/project.json assets/orbit/index.html assets/orbit/orbit.jpg assets/orbit/stars.js THIRD-PARTY.txt README.md NOTICE.md LICENSE @packageFiles
        if ($LASTEXITCODE) {throw 'Failed to package the Windows build'}
        $hash = (Get-FileHash -LiteralPath "dist\$archive" -Algorithm SHA256).Hash.ToLowerInvariant()
        Set-Content -LiteralPath 'dist\SHA256SUMS.txt' -Value "$hash  $archive" -Encoding Ascii
        Write-Host "Ready: $PSScriptRoot\dist\Serein.exe"
        if ($Task -eq 'Run') { & "$PSScriptRoot\dist\Serein.exe" }
    }
}
