# Copy only user projects, never engine resources or credentials.
param([string[]]$Source, [string]$Destination, [switch]$IncludeEditor)
$ErrorActionPreference='Stop'
$base=(Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if(!$Destination){$Destination=Join-Path $base 'data\workshop\library'}
$Destination=[IO.Path]::GetFullPath($Destination)
if(!$Destination.StartsWith("$base\",[StringComparison]::OrdinalIgnoreCase)){throw 'Destination must be in this workspace'}
if(!$Source){
    $steam=(Get-ItemProperty 'HKCU:\Software\Valve\Steam').SteamPath
    $Source=@(Get-Content -LiteralPath "$steam\steamapps\libraryfolders.vdf" -Encoding UTF8 | ForEach-Object {
        if($_ -match '"path"\s*"(.+)"'){
            $steamRoot=$matches[1].Replace('\\','\')
            $folder=Join-Path $steamRoot 'steamapps\workshop\content\431960'
            if(Test-Path -LiteralPath $folder){$folder}
            if($IncludeEditor){
                $folder=Join-Path $steamRoot 'steamapps\common\wallpaper_engine\projects\myprojects'
                if(Test-Path -LiteralPath $folder){$folder}
            }
        }
    })
}
if(!$Source){throw 'No workshop found'}
function Get-SereinFiles([string]$Directory) {
    foreach($f in Get-ChildItem -LiteralPath $Directory -Force){
        if($f.Attributes -band [IO.FileAttributes]::ReparsePoint){throw "Refusing link $($f.FullName)"}
        if($f.PSIsContainer){Get-SereinFiles $f.FullName}else{$f}
    }
}
function Assert-SereinDirectory([string]$Directory){
    $dir=[IO.DirectoryInfo]::new($Directory)
    while($dir){
        if($dir.Exists -and ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "Refusing link $dir"}
        $dir=$dir.Parent
    }
}
Assert-SereinDirectory $Destination
[IO.Directory]::CreateDirectory($Destination)|Out-Null
$stageRoot=Join-Path (Split-Path -Parent $Destination) 'backup-pending'
Assert-SereinDirectory $stageRoot
$rows=foreach($path in $Source){
    Assert-SereinDirectory $path
    foreach($item in Get-ChildItem -LiteralPath $path -Directory){
        if($item.Attributes -band [IO.FileAttributes]::ReparsePoint){throw "Refusing link $item"}
        if(!(Test-Path -LiteralPath "$($item.FullName)\project.json" -PathType Leaf)){throw "Missing project.json in $item"}
        $id=$item.Name
        if((Split-Path $path -Leaf) -eq 'myprojects'){$id="editor-$id"}
        $dest=Join-Path $Destination $id
        Assert-SereinDirectory $dest
        $fresh=!(Test-Path -LiteralPath $dest)
        $out=if($fresh){Join-Path $stageRoot ([guid]::NewGuid().ToString('N'))}else{$dest}
        if(!$fresh){$null=Get-SereinFiles $dest}
        $files=@(Get-SereinFiles $item.FullName)
        foreach($file in $files){
            $rel=$file.FullName.Substring($item.FullName.Length+1)
            $to=Join-Path $out $rel
            if($fresh){
                [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))|Out-Null
                [IO.File]::Copy($file.FullName,$to,$false)
            }
            $hash=(Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
            if(!$hash -or (Get-FileHash -LiteralPath $to -Algorithm SHA256).Hash -ne $hash){throw "Different version in $dest / $rel. No overwrite."}
            [pscustomobject]@{ID=$id;File=$rel;Bytes=$file.Length;SHA256=$hash;Source=$path;Copied=$fresh}
        }
        if($fresh){[IO.Directory]::Move($out,$dest)}
    }
}
$log=Join-Path (Split-Path -Parent $Destination) ("verified-"+[guid]::NewGuid().ToString('N')+".csv")
$rows|Export-Csv -LiteralPath $log -Encoding UTF8 -NoTypeInformation
[pscustomobject]@{Projects=($rows|Group-Object ID).Count;Files=$rows.Count;Bytes=($rows|Measure-Object Bytes -Sum).Sum;Manifest=$log}|Format-List
