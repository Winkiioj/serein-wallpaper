# Build one text file of notices from the exact crates used by this Windows build.
$ErrorActionPreference = 'Stop'
$crates = Get-ChildItem -LiteralPath (Join-Path $env:CARGO_HOME 'registry\src') -Directory
$names = & "$env:CARGO_HOME\..\tools\bin\cargo.exe" tree --offline --locked --prefix none --format '{p}' |
    ForEach-Object {if ($_ -match '^([\w-]+) v(\S+)' -and $Matches[1] -ne 'serein') { "$($Matches[1])-$($Matches[2])" }} |
    Sort-Object -Unique
if ($LASTEXITCODE -ne 0) {throw 'cargo tree failed'}
$licenses = [ordered]@{}
$list = [Text.StringBuilder]::new()
[void]$list.AppendLine('Serein | Windows dependency notices')
foreach ($notice in @('LICENSE.txt','NOTICE.txt')) {
    [void]$list.AppendLine("Microsoft.Web.WebView2 1.0.3800.47 | WebView2Loader.dll | $notice")
    [void]$list.AppendLine([IO.File]::ReadAllText((Join-Path $PSScriptRoot "..\docs\webview2\$notice")))
}
foreach ($name in $names) {
    $folder = $crates | ForEach-Object { Join-Path $_.FullName $name } | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (!$folder) {throw "No crate source for $name"}
    $manifest = Get-Content -LiteralPath (Join-Path $folder 'Cargo.toml') -Raw -Encoding UTF8
    $id = [regex]::Match($manifest,'(?m)^license = "([^"]+)"').Groups[1].Value
    $repo = [regex]::Match($manifest,'(?m)^repository = "([^"]+)"').Groups[1].Value
    [void]$list.AppendLine("$name  $id  $repo")
    $docs = Get-ChildItem -LiteralPath $folder -File | Where-Object { $_.Name -match '^(LICENSE|NOTICE|COPYING|UNLICENSE|COPYRIGHT)' }
    foreach ($doc in $docs) {
        $hash = (Get-FileHash -LiteralPath $doc.FullName).Hash
        if (!$licenses.Contains($hash)) {
            $licenses[$hash] = @{ Path = $doc.FullName; From = @() }
        }
        $licenses[$hash].From += "$name/$($doc.Name)"
    }
}
foreach ($file in $licenses.Values) {
    [void]$list.AppendLine()
    [void]$list.AppendLine(('=' * 72))
    [void]$list.AppendLine(($file.From -join ', '))
    [void]$list.AppendLine()
    [void]$list.AppendLine([IO.File]::ReadAllText($file.Path))
}
[IO.File]::WriteAllText((Join-Path $PSScriptRoot '..\dist\THIRD-PARTY.txt'),$list.ToString(),[Text.UTF8Encoding]::new($false))
