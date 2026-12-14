#Requires -Version 7.4
# This always builds its own fixture. Do not run a production installer as a test.
$ErrorActionPreference='Stop'
$folder=./scripts/build-installer.ps1 -Fixture
$id=Get-Content -LiteralPath "$folder/fixture.id" -Raw
if($id -cnotmatch '^[a-f0-9]{32}$' -or $folder -cne (Join-Path (Resolve-Path target).Path "deploy-$id")){
    throw 'invalid test root'
}
$local=Join-Path $folder 'Local'
$live=Join-Path $local 'Programs/flowGo'
$data=Join-Path $local 'flowGo'
$menu=Join-Path $folder 'TestMenu/flowGo.lnk'
$settings=Join-Path $data 'config/settings.json'
$marker=Join-Path $live 'flowgo-release.json'
$archive=Join-Path $data 'maintenance/previous'
$version=(cargo metadata --no-deps --locked --offline --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq 'flowgo-app' | Select-Object -ExpandProperty version
if($LASTEXITCODE){throw 'missing version'}
$v=[version]$version
$next="$($v.Major).$($v.Minor).$($v.Build+1)"
function Invoke-IsolatedMaintenance([string]$name,[int]$expected=0,[string]$mode=''){
    $arguments='/S'
    if($name -eq 'Uninstall'){
        # Use a private copy and _?= so the tested process returns its own exit code.
        $file=Join-Path $folder ("remove-"+[guid]::NewGuid().ToString('N')+'.exe')
        Copy-Item -LiteralPath "$live/Uninstall.exe" -Destination $file
        $arguments="/S $mode _?=$live"
    }else{
        $file=Join-Path $folder "$name.exe"
        if($mode -eq '/FROMFLOWGO'){$arguments+=' /FROMFLOWGO'}
    }
    $process=Start-Process -FilePath $file -WorkingDirectory $folder -ArgumentList $arguments -WindowStyle Hidden -PassThru
    if(!$process.WaitForExit(45000)){throw "timeout waiting for $name (PID $($process.Id))"}
    if($process.ExitCode -ne $expected){throw "$name $mode expected $expected, got $($process.ExitCode)"}
    Write-Output "$name $mode exit=$($process.ExitCode)"
}
function Assert-InstalledProgram([string]$label){
    $state=Get-Content -LiteralPath $marker -Raw | ConvertFrom-Json
    if(($state.version -join '.') -cne $label){throw 'installed version mismatch'}
    $index=0
    foreach($name in 'flowgo.exe','THIRD-PARTY.txt','Uninstall.exe'){
        if((Get-FileHash -LiteralPath "$live/$name").Hash -ne $state.files[$index]){throw "bad digest for $name"}
        $index++
    }
    if(!(Test-Path -LiteralPath $menu) -or $state.files[0] -ne (Get-FileHash "$folder/flowgo.exe").Hash){
        throw 'missing shortcut or unexpected program'
    }
}
. "$PSScriptRoot/test-installer-pages.ps1"
Assert-FixturePage '安装'
if((Test-Path $data) -or (Test-Path $live) -or (Test-Path $menu)){throw 'cancelled setup created application files'}
Invoke-IsolatedMaintenance setup-a
Assert-InstalledProgram $version
./scripts/test-desktop.ps1 -Release -InstalledFixture $folder
$original=(Get-FileHash -LiteralPath $settings).Hash
$initial=(Get-FileHash -LiteralPath $marker).Hash
Assert-FixturePage '升级'
Invoke-IsolatedMaintenance setup-a 17
Invoke-IsolatedMaintenance damaged 11
$package=Join-Path $folder 'setup-b.exe'
$signature=[IO.File]::ReadAllBytes("$package.sig")
$manifest=[IO.File]::ReadAllBytes("$package.json")
try{
    Copy-Item -LiteralPath "$package.foreign" -Destination "$package.sig" -Force
    Invoke-IsolatedMaintenance setup-b 15
    [IO.File]::WriteAllBytes("$package.sig",$signature)
    [IO.File]::AppendAllText("$package.json",' ')
    Invoke-IsolatedMaintenance setup-b 15
    [IO.File]::WriteAllBytes("$package.json",$manifest)
    [IO.File]::WriteAllBytes("$package.sig",[byte[]]::new(383))
    Invoke-IsolatedMaintenance setup-b 15
}finally{
    [IO.File]::WriteAllBytes("$package.sig",$signature)
    [IO.File]::WriteAllBytes("$package.json",$manifest)
}
if((Get-FileHash -LiteralPath $marker).Hash -ne $initial -or (Get-FileHash -LiteralPath $settings).Hash -ne $original){
    throw 'invalid update replaced a live file'
}
Invoke-IsolatedMaintenance setup-b 0 '/FROMFLOWGO'
Assert-InstalledProgram $next
if((Get-FileHash -LiteralPath $settings).Hash -ne $original -or !(Test-Path "$archive/program/flowgo.exe")){
    throw 'missing prior version or settings changed during upgrade'
}
$state=Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json -AsHashtable
$oldHome=$state.preferences.home
$state.preferences.home='List'
$state.preferences.private=$true
$state | ConvertTo-Json -Depth 30 | Set-Content -LiteralPath $settings -Encoding utf8NoBOM
Assert-FixturePage '卸载'
Assert-FixturePage '回退'
Assert-InstalledProgram $next
Invoke-IsolatedMaintenance Uninstall 0 '/ROLLBACK'
Assert-InstalledProgram $version
$after=(Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json).preferences
$checkpoint=(Get-Content -LiteralPath "$data/config/settings.previous" -Raw | ConvertFrom-Json).preferences
if($after.home -ne $oldHome -or !$after.private -or $checkpoint.home -ne 'List'){throw 'failed settings rollback'}
Invoke-IsolatedMaintenance Uninstall 18 '/ROLLBACK'
$startup=Join-Path $local 'TestStartup'
$command='"'+(Join-Path $live 'flowgo.exe')+'" --background'
function Set-FixtureStartup([string]$value) {
    $state=Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json -AsHashtable
    $state.preferences.autostart=$true
    $state | ConvertTo-Json -Depth 30 | Set-Content -LiteralPath $settings -Encoding utf8NoBOM
    Set-Content -LiteralPath $startup -Value $value -NoNewline -Encoding utf8NoBOM
}
Set-FixtureStartup $command
Invoke-IsolatedMaintenance Uninstall
$kept=(Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json).preferences
if((Test-Path $live) -or (Test-Path $menu) -or (Test-Path $archive) -or (Test-Path $startup) -or
   $kept.autostart -or !$kept.private -or $kept.home -ne $oldHome){
    throw 'default removal did not preserve settings or left a program behind'
}
Invoke-IsolatedMaintenance setup-a
Assert-InstalledProgram $version
$keep=(Get-FileHash -LiteralPath $settings).Hash
$edited=$command+' --changed'
Set-Content -LiteralPath $startup -Value $edited -NoNewline -Encoding utf8NoBOM
$cache=Join-Path $data 'file-index-v1.cache'
$cacheData=@{version=1;scope=$after.files;view=@{revision=0;coverage=@();changes=@();gap=$false;cache_failed=$false;sequence=0}}
$cacheData | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $cache -Encoding utf8NoBOM
Invoke-IsolatedMaintenance Uninstall 0 '/TESTCACHE'
if((Test-Path $live) -or (Test-Path $cache) -or (Get-Content $startup -Raw) -cne $edited -or (Get-FileHash $settings).Hash -ne $keep){throw 'cache selection mismatch'}
Invoke-IsolatedMaintenance setup-a
Assert-InstalledProgram $version
Set-Content -LiteralPath "$data/config/user.txt" -Value 'unrelated' -NoNewline
Set-Content -LiteralPath $menu -Value 'changed' -NoNewline
Set-FixtureStartup $edited
Invoke-IsolatedMaintenance Uninstall 0 '/TESTDATA'
if((Test-Path $live) -or (Test-Path $settings) -or (Test-Path "$data/config/settings.previous") -or
    (Get-Content $startup -Raw) -cne $edited -or (Get-Content "$data/config/user.txt" -Raw) -cne 'unrelated' -or (Get-Content $menu -Raw) -cne 'changed'){
    throw 'personal data cleanup removed unrelated content or retained managed data'
}
Write-Output "passed isolated lifecycle in $folder"
