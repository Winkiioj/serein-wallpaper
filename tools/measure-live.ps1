# Visible desktop test. Only run intentionally, with both players closed.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]]$Items,
    [ValidatePattern('^[A-Za-z0-9_-]+$')][string]$Label='sample',
    [ValidateRange(12,300)][int]$Seconds=35,
    [ValidateRange(0,2)][int]$Quality=0,
    [switch]$AllowWeb
)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath (Split-Path $PSScriptRoot -Parent)
if(Get-Process serein,wallpaper32,wallpaper64 -ErrorAction SilentlyContinue){throw 'Close active players before measuring'}
$library=(Resolve-Path 'data/workshop/library').Path
$release=(Resolve-Path 'dist').Path
$folder=Join-Path (Resolve-Path '.local/tmp').Path "test-$Label"
$root=Join-Path $folder 'data'
foreach($id in $Items){
 if($id -notmatch '^[0-9]+$'){throw 'Use numeric workshop IDs'}
 $manifest=Get-Content -LiteralPath "$library\$id\project.json" -Raw -Encoding UTF8|ConvertFrom-Json
 if($manifest.type -notin 'video','web','scene' -or ($manifest.type -eq 'web' -and !$AllowWeb)){throw 'Unsupported or unapproved Web project'}
}
New-Item -ItemType Directory -Path $root -Force|Out-Null
Copy-Item -LiteralPath "$release\Serein.exe","$release\WebView2Loader.dll" -Destination $folder -Force
[IO.File]::WriteAllText("$root\session.json",('{"quality":'+$Quality+',"auto":true}'))
$env:TMP=$env:TEMP=(Resolve-Path .local/tmp).Path
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public class SereinMeasure {
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string a,string b);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w,out int p);
 [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr w,uint m,UIntPtr a,IntPtr b,uint f,uint t,out UIntPtr r);
 public static int Owner() {int p; GetWindowThreadProcessId(FindWindow("Serein.Wallpaper.Agent.1",null),out p);return p;}
 public static bool Apply() {UIntPtr r; return SendMessageTimeout(FindWindow("Serein.Wallpaper.Agent.1",null),0x8015,(UIntPtr)2,IntPtr.Zero,3,8000,out r)!=IntPtr.Zero && r.ToUInt64()==1;}
}
'@
$agent=Start-Process -WindowStyle Hidden -PassThru -FilePath "$folder\Serein.exe" -WorkingDirectory $folder -ArgumentList '--background'
try{
Start-Sleep -Milliseconds 1500
$ownerId=[SereinMeasure]::Owner()
if($agent.HasExited -or $ownerId -ne $agent.Id){throw 'Unexpected renderer'}
function Get-RendererState {Get-Content -LiteralPath "$root/session.json" -Raw -Encoding UTF8 | ConvertFrom-Json}
function Set-RendererItem($i) {
 [IO.File]::WriteAllText("$root/selection.json",($i | ConvertTo-Json -Depth 6))
 if([SereinMeasure]::Owner() -ne $ownerId -or ![SereinMeasure]::Apply()){throw 'Could not apply'}
 $s=Get-RendererState
 if($s.error -or $s.current.path -ne $i.path){throw $s.error}
}
function Get-GpuClock {
 $sum=0.0; $decoder=0.0; $d3d=0.0
 foreach($row in (Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUEngine -Property Name,RunningTime)){
  if($row.Name -match '^pid_(\d+)_' -and [int]$Matches[1] -in $ids){
   $sum+=$row.RunningTime
   if($row.Name -match 'Decode'){$decoder+=$row.RunningTime}
   if($row.Name -match '_3D'){$d3d+=$row.RunningTime}
  }
 }
 $cpu=0.0;$mem=0.0;$working=0.0
 foreach($proc in (Get-Process -Id $ids -ErrorAction SilentlyContinue)){
  $cpu+=$proc.TotalProcessorTime.TotalMilliseconds
  $mem+=$proc.PrivateMemorySize64
  $working+=$proc.WorkingSet64
 }
 return @{t=$sw.Elapsed.TotalSeconds;cpu=$cpu;mem=$mem;ws=$working;gpu=$sum;decode=$decoder;d3d=$d3d}
}
$rows=@()
$last=$null
 foreach($id in $Items){
  $dir="$library\$id"
  $p=Get-Content -LiteralPath "$dir\project.json" -Raw -Encoding UTF8|ConvertFrom-Json
  $path=if($p.type -eq 'video'){Join-Path $dir $p.file}else{"$dir\project.json"}
  $item=@{path=$path;kind=(Get-Culture).TextInfo.ToTitleCase($p.type);title=$p.title;preview="$dir\preview.jpg";still=$null;source='Steam'}
  if($last -and (Get-RendererState).current.path -ne $last){throw 'Wallpaper changed externally'}
  Set-RendererItem $item
  $last=$path
  $sw=[Diagnostics.Stopwatch]::StartNew()
  $duration=if($p.type -eq 'video'){$Seconds}else{13}
  Start-Sleep -Milliseconds $(if($p.type -eq 'web'){4000}elseif($p.type -eq 'video'){380}else{1500})
  $s=Get-RendererState
  "$id $($s.note) error=$($s.error) suspended=$($s.suspended)"
  if($s.error -or $s.suspended -or $s.current.path -ne $path -or ($p.type -eq 'web' -and $s.note -notlike 'WebView2*')){throw 'Not playing'}
  $ids=@($ownerId)
  if($p.type -eq 'web'){
   $procs=Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,Name
   do{
    $extra=@($procs|Where-Object {$_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids -and $_.Name -eq 'msedgewebview2.exe'} | Select-Object -ExpandProperty ProcessId)
    $ids+=$extra
   }while($extra.Count)
  }
  $dedicated=0.0
  foreach($gpu in Get-CimInstance Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory){if($gpu.Name -match '^pid_(\d+)_' -and [int]$matches[1] -in $ids){$dedicated+=$gpu.DedicatedUsage}}
  $a=Get-GpuClock
  while($sw.Elapsed.TotalSeconds -lt $duration){
   Start-Sleep -Milliseconds 355
   $b=Get-GpuClock
   $dt=$b.t-$a.t
   $rows+=[pscustomobject]@{version=$Label;id=$id;sec=[math]::Round($b.t,3);dt=[Math]::Round($dt,4);procs=$ids.Count;cpu=[math]::Round(($b.cpu-$a.cpu)/$dt/10/[Environment]::ProcessorCount,4);gpu=[math]::Round(($b.gpu-$a.gpu)/$dt/1e5,4);decode=[math]::Round(($b.decode-$a.decode)/$dt/1e5,4);d3d=[math]::Round(($b.d3d-$a.d3d)/$dt/1e5,4);private=[math]::Round($b.mem/1MB,2);working=[math]::Round($b.ws/1MB,2);dedicated=[math]::Round($dedicated/1MB,2)}
   $a=$b
  }
  if((Get-RendererState).suspended){throw 'Auto paused during measurement'}
  $rows|Export-Csv ".local/tmp/$Label.csv" -NoTypeInformation
  $rows |Where-Object id -eq $id | Measure-Object -Property gpu,cpu,private,working,dedicated -Average -Maximum|Format-Table Property,Average,Maximum
 }
}finally{
 if(!$agent.HasExited -and [SereinMeasure]::Owner() -eq $agent.Id){
   $quit=Start-Process -FilePath "$folder\Serein.exe" -WindowStyle Hidden -PassThru -ArgumentList '--quit'
   $null=$quit.WaitForExit(5000)
   if(!$agent.WaitForExit(8000)){throw 'Could not close test player'}
 }
}
