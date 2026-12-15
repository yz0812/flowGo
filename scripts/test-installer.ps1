#Requires -Version 7.4
# This always builds its own fixture. Do not run a production installer as a test.
param([string]$BaselineProgram,[string]$BaselineSha256,[switch]$SkipGuide,[switch]$BeforeFirstLaunch)
if($SkipGuide -and !$BaselineProgram){throw 'SkipGuide requires a pinned baseline program'}
if($BeforeFirstLaunch -and (!$BaselineProgram -or $SkipGuide)){
    throw 'BeforeFirstLaunch requires a pinned baseline and cannot run the guide'
}
$ErrorActionPreference='Stop'
$folder=./scripts/build-installer.ps1 -Fixture -BaselineProgram $BaselineProgram -BaselineSha256 $BaselineSha256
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
    if(!$process.WaitForExit(45000)){throw "timeout waiting for $name (PID $($process.Id), fixture $id)"}
    if($process.ExitCode -ne $expected){
        $hex=$process.ExitCode.ToString('X8')
        $digest=(Get-FileHash -LiteralPath $file -Algorithm SHA256 -ErrorAction SilentlyContinue).Hash
        throw "$name $mode expected $expected, got $($process.ExitCode) (0x$hex), PID $($process.Id), fixture $id, SHA-256 $digest"
    }
    Write-Output "$name $mode exit=$($process.ExitCode)"
}
function Assert-InstalledProgram([string]$label,[string]$expectedProgram="$folder/flowgo.exe"){
    $state=Get-Content -LiteralPath $marker -Raw | ConvertFrom-Json
    if(($state.version -join '.') -cne $label){throw 'installed version mismatch'}
    $index=0
    foreach($name in 'flowgo.exe','THIRD-PARTY.txt','Uninstall.exe'){
        if((Get-FileHash -LiteralPath "$live/$name").Hash -ne $state.files[$index]){throw "bad digest for $name"}
        $index++
    }
    if(!(Test-Path -LiteralPath $menu) -or $state.files[0] -ne (Get-FileHash -LiteralPath $expectedProgram).Hash){
        throw 'missing shortcut or unexpected program'
    }
}
if(!$BeforeFirstLaunch){
    . "$PSScriptRoot/test-installer-pages.ps1"
    Assert-FixturePage '安装'
    if((Test-Path $data) -or (Test-Path $live) -or (Test-Path $menu)){throw 'cancelled setup created application files'}
}
if($BaselineProgram){
    # The previous executable is packaged, checked and restored, never launched.
    # Only the current build opens the old profile. Both helpers are built here.
    Invoke-IsolatedMaintenance setup-prior
    Assert-InstalledProgram '0.0.99' "$folder/prior.exe"
    New-Item -ItemType Directory -Path "$data/config" -Force | Out-Null
    $preferences=[ordered]@{home='Minimal';favorites=@('notepad');appearance='Dark';accent='Indigo'
        collection=@{groups=@('Tools');labels=@{notepad=@{category='Tools';name='Editor'}}}}
    if(!$SkipGuide){$preferences.onboarded=$true}
    $legacy=@{version=0;preferences=$preferences} | ConvertTo-Json -Compress -Depth 6
    Set-Content -LiteralPath $settings -Value $legacy -Encoding utf8NoBOM -NoNewline
    Invoke-IsolatedMaintenance setup-a
    Assert-InstalledProgram $version
    if((Get-Content -LiteralPath $settings -Raw) -cne $legacy -or
        (Get-FileHash -LiteralPath "$archive/program/flowgo.exe").Hash -ne $BaselineSha256){
        throw 'Upgrade failed to retain the legacy profile and prior executable'
    }
    function Assert-MigratedProfile($document){
        $prefs=$document.preferences
        if($document.version -ne 1 -or !$prefs.onboarded -or $prefs.home -ne 'Minimal' -or
            $prefs.appearance -ne 'Dark' -or $prefs.accent -ne 'Indigo' -or
            ($prefs.favorites -join ',') -cne 'notepad' -or
            ($prefs.collection.groups -join ',') -cne 'Tools' -or
            $prefs.collection.labels.notepad.name -cne 'Editor' -or
            $prefs.collection.labels.notepad.category -cne 'Tools' -or
            $prefs.autostart -or $prefs.clipboard.history -or $prefs.files.enabled -or
            $prefs.indexed_apps -or $prefs.discovery -ne 'Basic'){
            throw 'Migration or rollback changed presentation or enabled optional features'
        }
    }
    if($BeforeFirstLaunch){
        # The user rolls back before the new launcher can migrate any settings.
        Invoke-IsolatedMaintenance setup-a 17
        Assert-InstalledProgram $version
        if((Get-Content -LiteralPath $settings -Raw) -cne $legacy){
            throw 'Rejected reinstall altered the legacy profile'
        }
    }else{
        ./scripts/test-desktop.ps1 -Release -InstalledFixture $folder
        Assert-MigratedProfile (Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json)
    }
    Invoke-IsolatedMaintenance Uninstall 0 '/ROLLBACK'
    Assert-InstalledProgram '0.0.99' "$folder/prior.exe"
    if($BeforeFirstLaunch){
        if((Get-Content -LiteralPath $settings -Raw) -cne $legacy){
            throw 'Rollback changed the unmigrated legacy profile'
        }
    }else{
        Assert-MigratedProfile (Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json)
    }
    Invoke-IsolatedMaintenance Uninstall
    if((Test-Path $live) -or !(Test-Path $settings)){throw 'Unexpected baseline uninstall result'}
    if($BeforeFirstLaunch){
        Write-Output "passed distinct binary upgrade and rollback before first launch in $folder"
    }else{
        Write-Output "passed distinct binary upgrade, schema 0 migration and rollback (skip guide=$SkipGuide) in $folder"
    }
    return
}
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
