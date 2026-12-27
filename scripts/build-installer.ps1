#Requires -Version 7.4
# Local Windows x64 builds only. Does not start the installer or publish files.
param([switch]$Fixture,[string]$BaselineProgram,[string]$BaselineSha256,[Security.Cryptography.RSA]$NoticeKey,[string]$Changes,[string]$Permissions)
if($BaselineProgram -or $BaselineSha256){
    if(!$Fixture -or !$BaselineProgram -or $BaselineSha256 -notmatch '^[0-9a-f]{64}$'){
        throw 'Supply a pinned local baseline only with -Fixture'
    }
}
if($NoticeKey -and ($Fixture -or !$Changes -or !$Permissions -or !$env:FLOWGO_RELEASE_MODULUS)){
    throw 'Supply release notes, permission changes and a pinned public modulus for local signing only'
}
if(!$Fixture -and $env:FLOWGO_RELEASE_MODULUS -and !$NoticeKey){
    throw 'A pinned installer requires -NoticeKey to embed the signed manifest'
}
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
if((Get-Location).Path -ne $root){throw 'run at workspace root'}
$compiler=if($env:FLOWGO_MAKENSIS){(Get-Item -LiteralPath $env:FLOWGO_MAKENSIS).FullName}else{(Get-Command makensis.exe -CommandType Application).Source}
$version=(cargo metadata --no-deps --locked --offline --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq 'flowgo-app' | Select-Object -ExpandProperty version
if($LASTEXITCODE -or $version -notmatch '^\d+\.\d+\.\d+$'){throw 'expected a three-part version'}
$id=[guid]::NewGuid().ToString('N')
$prefix=if($Fixture){'deploy'}else{'package'}
$folder=Join-Path $root "target/$prefix-$id"
New-Item -ItemType Directory -Path $folder -ErrorAction Stop | Out-Null
$features=@()
if($Fixture){
    New-Item -ItemType Directory -Path "$folder/Local","$folder/TestMenu","$folder/TestDesktop" | Out-Null
    Set-Content -LiteralPath "$folder/fixture.id" -Value $id -Encoding ascii -NoNewline
    $features=@('--features','installer-fixture')
}
$notices=Join-Path (./scripts/collect-notices.ps1) 'THIRD-PARTY.txt'
cargo build --locked --offline --release -q -j1 -p flowgo-app --bin flowgo
if($LASTEXITCODE){throw 'launcher build failed'}
$program=Join-Path $folder 'flowgo.exe'
$helper=Join-Path $folder 'flowgo-maintenance.exe'
Copy-Item -LiteralPath "$root/target/release/flowgo.exe" -Destination $program
$keyPair=$null
try {
    $envBackup=@{}
    foreach($key in 'FLOWGO_PACKAGE_PROGRAM','FLOWGO_PACKAGE_NOTICES','FLOWGO_TEST_PACKAGE','FLOWGO_TEST_PUBLISHER'){
        $envBackup[$key]=[Environment]::GetEnvironmentVariable($key)
    }
    function Build-PinnedHelper([string]$payload,[string]$destination){
        $env:FLOWGO_PACKAGE_PROGRAM=(Get-FileHash -LiteralPath $payload).Hash.ToLowerInvariant()
        $env:FLOWGO_PACKAGE_NOTICES=(Get-FileHash -LiteralPath $notices).Hash.ToLowerInvariant()
        cargo build --locked --offline --release -q -j1 -p flowgo-app --bin flowgo-maintenance @features
        if($LASTEXITCODE){throw 'maintenance build failed'}
        Copy-Item -LiteralPath "$root/target/release/flowgo-maintenance.exe" -Destination $destination
    }
    try {
        if($Fixture){
            $env:FLOWGO_TEST_PACKAGE=$folder
            $keyPair=[Security.Cryptography.RSA]::Create(3072)
            $publicKey=$keyPair.ExportParameters($false)
            if([Convert]::ToHexString($publicKey.Exponent) -cne '010001'){throw 'unexpected RSA exponent'}
            $env:FLOWGO_TEST_PUBLISHER=[Convert]::ToHexString($publicKey.Modulus)
        }
        Build-PinnedHelper $program $helper
        if($BaselineProgram){
            $prior=Join-Path $folder 'prior.exe'
            $priorHelper=Join-Path $folder 'prior-maintenance.exe'
            Copy-Item -LiteralPath $BaselineProgram -Destination $prior
            if((Get-FileHash -LiteralPath $prior).Hash -ne $BaselineSha256 -or
               (Get-FileHash -LiteralPath $program).Hash -eq $BaselineSha256){
                throw 'Expected the pinned, different prior executable'
            }
            Build-PinnedHelper $prior $priorHelper
        }
    }finally{
        foreach($key in $envBackup.Keys){[Environment]::SetEnvironmentVariable($key,$envBackup[$key])}
    }
    function New-LocalInstaller([string]$name,[string]$release,[string]$materials,[string]$payload=$program,[string]$maintenance=$helper,[string]$destination=$folder){
        $out=Join-Path $destination "$name.exe"
        $options=@('-V2','-WX','-NOCD','-INPUTCHARSET','UTF8',"-DOUTPUT=$out","-DHELPER=$maintenance",
                   "-DPROGRAM=$payload","-DNOTICES=$materials","-DVERSION=$release")
        if($Fixture){$options+="-DTESTROOT=$folder"}
        $unsigned=$name -eq 'setup-local' -or (!$Fixture -and !$NoticeKey)
        if($unsigned){
            $options+='-DLOCAL_OVERWRITE'
        }
        & $compiler @options (Join-Path $root 'packaging/windows/flowgo.nsi') | Out-Host
        if($LASTEXITCODE -or !(Test-Path -LiteralPath $out -PathType Leaf)){throw 'installer compilation failed'}
        if(!$unsigned){
            ./scripts/new-release-notice.ps1 -Embed -Key $NoticeKey -Installer $out -Program $payload -Notices $notices -Version $release -Changes $Changes -Permissions $Permissions
        }
        $size=(Get-Item -LiteralPath $out).Length
        if($size -gt 40000000){throw 'installer size exceeds 40 MB'}
        Write-Host "$name $size bytes $((Get-FileHash -LiteralPath $out).Hash)"
    }
    if($Fixture){
        $v=[version]$version
        $next="$($v.Major).$($v.Minor).$($v.Build+1)"
        $bad=Join-Path $folder 'damaged.txt'
        Set-Content -LiteralPath $bad -Value 'fixture' -Encoding ascii
        # Use the production signing path with a per-run preview key.
        $NoticeKey=$keyPair
        $Changes='隔离验证安装、离线更新和回退'
        $Permissions='不增加访问权限'
        $savedModulus=$env:FLOWGO_RELEASE_MODULUS
        $savedChannel=$env:FLOWGO_RELEASE_CHANNEL
        try{
            $env:FLOWGO_RELEASE_MODULUS=[Convert]::ToHexString($publicKey.Modulus)
            $env:FLOWGO_RELEASE_CHANNEL='preview'
            if($BaselineProgram){
                New-LocalInstaller 'setup-prior' '0.0.99' $notices $prior $priorHelper
            }
            New-LocalInstaller 'setup-a' $version $notices
            New-LocalInstaller 'setup-local' $version $notices
            New-LocalInstaller 'setup-b' $next $notices
            New-LocalInstaller 'damaged' $next $bad
        }finally{
            $env:FLOWGO_RELEASE_MODULUS=$savedModulus
            $env:FLOWGO_RELEASE_CHANNEL=$savedChannel
        }
    }elseif($NoticeKey){
        $channel=if(!$env:FLOWGO_RELEASE_CHANNEL){'stable'}else{$env:FLOWGO_RELEASE_CHANNEL}
        if($channel -cnotin 'stable','preview'){throw 'Invalid release channel'}
        # Keep detached full-file signatures for earlier clients and the notice feed.
        $name="flowGo-$version-windows-x64-setup"
        $release=(New-Item -ItemType Directory -Path (Join-Path $folder 'release')).FullName
        New-LocalInstaller $name $version $notices -destination $release
        $installer=Join-Path $release "$name.exe"
        foreach($ext in 'json','sig'){
            Copy-Item -LiteralPath "$installer.$ext" -Destination (Join-Path $release "flowgo-$channel.$ext")
        }
    }else{
        New-LocalInstaller "flowGo-$version-x64-local-unsigned" $version $notices
    }
    Write-Output $folder
}finally{
    if($keyPair){$keyPair.Dispose()}
}
