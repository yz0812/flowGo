#Requires -Version 7.4
# This always builds its own fixture. Do not run a production installer as a test.
param([string]$BaselineProgram,[string]$BaselineSha256,[switch]$SkipGuide,[switch]$BeforeFirstLaunch,[switch]$Silent)
if($Silent -and $PSBoundParameters.Count -ne 1){throw 'Run the silent update scenario separately'}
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
$desktop=Join-Path $folder 'TestDesktop/flowGo.lnk'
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
    if($state.files[0] -ne (Get-FileHash -LiteralPath $expectedProgram).Hash){throw 'unexpected program'}
    $shell=New-Object -ComObject WScript.Shell
    foreach($path in $menu,$desktop){
        if(!(Test-Path -LiteralPath $path)){throw "missing shortcut $path"}
        $link=$shell.CreateShortcut($path)
        if($link.TargetPath -ne (Join-Path $live 'flowgo.exe') -or $link.Arguments -cne '--show'){
            throw "wrong shortcut destination $path"
        }
    }
}
# A renamed installer without either companion must work. Only mutate copies
# of its trailer, leaving the NSIS image and its own CRC untouched.
$standalone=Join-Path $folder 'standalone.exe'
Copy-Item -LiteralPath "$folder/setup-b.exe" -Destination $standalone
function New-InvalidInstaller([string]$kind){
    $bytes=[IO.File]::ReadAllBytes($standalone)
    if([Text.Encoding]::ASCII.GetString($bytes,$bytes.Length-8,8) -cne 'FGOSIG01'){throw 'missing embedded manifest'}
    $length=[BitConverter]::ToUInt32($bytes,$bytes.Length-12)
    $offset=$bytes.Length-12-384-$length
    switch($kind){
        'foreign' {
            $prefix=[Text.Encoding]::ASCII.GetBytes("flowGo.windows.embedded.v1`0")
            $inputBytes=[byte[]]($prefix+$bytes[$offset..($offset+$length-1)])
            $other=[Security.Cryptography.RSA]::Create(3072)
            try{
                $signature=$other.SignData($inputBytes,[Security.Cryptography.HashAlgorithmName]::SHA256,[Security.Cryptography.RSASignaturePadding]::Pss)
                $signature.CopyTo($bytes,$offset+$length)
            }finally{$other.Dispose()}
        }
        'modified' { $bytes[$offset+$length-3]=$bytes[$offset+$length-3] -bxor 1 }
        'truncated' { [Array]::Resize([ref]$bytes,$bytes.Length-1) }
        'stripped' { [Array]::Resize([ref]$bytes,$offset) }
        default { throw 'unknown fixture' }
    }
    [IO.File]::WriteAllBytes("$folder/$kind.exe",$bytes)
}
New-InvalidInstaller foreign
if($Silent){
    # flowGo quits before a silent update, so every outcome must bring it back.
    # The program runs hidden in the background with all user folders redirected.
    $endpoint=Join-Path $data 'desktop.endpoint'
    $program=Join-Path $live 'flowgo.exe'
    function Get-FixtureProgram {
        Get-Process -Name flowgo -ErrorAction SilentlyContinue | Where-Object Path -eq $program
    }
    function Assert-Relaunched([string]$name,[int]$code,[string]$label){
        Remove-Item -LiteralPath $endpoint -ErrorAction Ignore
        Invoke-IsolatedMaintenance $name $code '/FROMFLOWGO'
        $deadline=[DateTime]::UtcNow.AddSeconds(15)
        while(!(Test-Path -LiteralPath $endpoint) -and [DateTime]::UtcNow -lt $deadline){Start-Sleep -Milliseconds 100}
        $running=@(Get-FixtureProgram)
        $ready=Test-Path -LiteralPath $endpoint
        $running | Stop-Process -Force
        $running | Wait-Process -Timeout 10
        if(!$ready -or $running.Count -ne 1){throw "$name exit $code left flowGo closed"}
        Assert-InstalledProgram $label
        Write-Output "$name exit=$code relaunched $label"
    }
    $redirect=@{LOCALAPPDATA=$local;APPDATA=$local;ProgramData=$local;PUBLIC=$local;USERPROFILE=$local
        ProgramFiles=$local;'ProgramFiles(x86)'=$local;FLOWGO_FIXTURE=$local}
    $saved=@{}
    Invoke-IsolatedMaintenance setup-a
    New-Item -ItemType Directory -Path "$data/config" -Force | Out-Null
    '{"version":1,"preferences":{"onboarded":true,"run_as_admin":false}}' | Set-Content -LiteralPath $settings -Encoding utf8NoBOM
    try{
        foreach($key in $redirect.Keys){
            $saved[$key]=[Environment]::GetEnvironmentVariable($key)
            [Environment]::SetEnvironmentVariable($key,$redirect[$key])
        }
        Assert-Relaunched damaged 11 $version
        Assert-Relaunched foreign 15 $version
        Assert-Relaunched standalone 0 $next
        Assert-Relaunched setup-a 17 $next
        # A run that flowGo did not start leaves it closed.
        Invoke-IsolatedMaintenance setup-b
        Start-Sleep -Seconds 2
        if(@(Get-FixtureProgram).Count){throw 'An ordinary install started flowGo'}
    }finally{
        foreach($key in $saved.Keys){[Environment]::SetEnvironmentVariable($key,$saved[$key])}
        Get-FixtureProgram | Stop-Process -Force
    }
    Invoke-IsolatedMaintenance Uninstall
    if(Test-Path -LiteralPath $live){throw 'Unexpected uninstall result'}
    Write-Output "passed silent update recovery in $folder"
    return
}
if(!$BeforeFirstLaunch){
    . "$PSScriptRoot/test-installer-pages.ps1"
    Assert-FixturePage '安装'
    if((Test-Path $data) -or (Test-Path $live) -or (Test-Path $menu) -or (Test-Path $desktop)){throw 'cancelled setup created application files'}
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
        Invoke-IsolatedMaintenance setup-a
        Assert-InstalledProgram $version
        if((Get-Content -LiteralPath $settings -Raw) -cne $legacy){
            throw 'Same-version reinstall altered the legacy profile'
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
Assert-FixturePage '安装' -Complete
Assert-InstalledProgram $version
$pending=(Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json).preferences
if($pending.run_as_admin -or $pending.onboarded -or $pending.autostart){throw 'admin opt-out was not preserved for onboarding'}
if((Test-Path "$local/TestStartup") -or (Test-Path "$data/desktop.endpoint")){throw 'unexpected startup after install'}
./scripts/test-desktop.ps1 -Release -InstalledFixture $folder
$original=(Get-FileHash -LiteralPath $settings).Hash
$initial=(Get-FileHash -LiteralPath $marker).Hash
Assert-FixturePage '升级'
Assert-FixturePage '覆盖安装' -Complete
Assert-InstalledProgram $version
if((Get-FileHash -LiteralPath $settings).Hash -ne $original){throw 'overwrite changed settings'}
Invoke-IsolatedMaintenance setup-a
Assert-InstalledProgram $version
Invoke-IsolatedMaintenance damaged 11
Invoke-IsolatedMaintenance foreign 15
foreach($kind in 'modified','truncated','stripped'){
    New-InvalidInstaller $kind
    Invoke-IsolatedMaintenance $kind 15
}
if((Get-FileHash -LiteralPath $marker).Hash -ne $initial -or (Get-FileHash -LiteralPath $settings).Hash -ne $original){
    throw 'invalid update replaced a live file'
}
Invoke-IsolatedMaintenance standalone
Assert-InstalledProgram $next
Invoke-IsolatedMaintenance standalone 0 '/FROMFLOWGO'
Invoke-IsolatedMaintenance setup-a 17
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
if((Test-Path $live) -or (Test-Path $menu) -or (Test-Path $desktop) -or (Test-Path $archive) -or (Test-Path $startup) -or
   $kept.autostart -or !$kept.private -or $kept.home -ne $oldHome){
    throw 'default removal did not preserve settings or left a program behind'
}
# A new custom install may choose startup without changing any other setting.
$defaultLive=$live
$live=Join-Path $folder 'Custom Path/中文目录/flowGo'
$marker=Join-Path $live 'flowgo-release.json'
Assert-FixturePage '安装' -Complete -Custom
Assert-InstalledProgram $version
$registered='"'+(Join-Path $live 'flowgo.exe')+'" --background'
if((Test-Path $defaultLive) -or (Get-Content $startup -Raw) -cne $registered -or
    !(Get-Content $settings -Raw | ConvertFrom-Json).preferences.autostart){throw 'custom installation failed'}
Invoke-IsolatedMaintenance setup-b
Assert-InstalledProgram $next
Invoke-IsolatedMaintenance Uninstall 0 '/ROLLBACK'
Assert-InstalledProgram $version
Invoke-IsolatedMaintenance Uninstall
if((Test-Path $startup) -or (Test-Path $live) -or (Test-Path $desktop) -or (Test-Path $menu) -or
    (Get-Content $settings -Raw | ConvertFrom-Json).preferences.autostart){throw 'custom uninstall failed'}
$live=$defaultLive
$marker=Join-Path $live 'flowgo-release.json'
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
Set-Content -LiteralPath $desktop -Value 'edited desktop link' -NoNewline
Set-FixtureStartup $edited
Invoke-IsolatedMaintenance Uninstall 0 '/TESTDATA'
if((Test-Path $live) -or (Test-Path $settings) -or (Test-Path "$data/config/settings.previous") -or
    (Get-Content $desktop -Raw) -cne 'edited desktop link' -or
    (Get-Content $startup -Raw) -cne $edited -or (Get-Content "$data/config/user.txt" -Raw) -cne 'unrelated' -or (Get-Content $menu -Raw) -cne 'changed'){
    throw 'personal data cleanup removed unrelated content or retained managed data'
}
Write-Output "passed isolated lifecycle in $folder"
