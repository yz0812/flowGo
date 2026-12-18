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
    function New-LocalInstaller([string]$name,[string]$release,[string]$materials,[string]$payload=$program,[string]$maintenance=$helper){
        $out=Join-Path $folder "$name.exe"
        $options=@('-V2','-WX','-NOCD','-INPUTCHARSET','UTF8',"-DOUTPUT=$out","-DHELPER=$maintenance",
                   "-DPROGRAM=$payload","-DNOTICES=$materials","-DVERSION=$release")
        if($Fixture){$options+="-DTESTROOT=$folder"}
        if($name -eq 'setup-local' -or (!$Fixture -and !$NoticeKey -and !$env:FLOWGO_RELEASE_MODULUS)){
            $options+='-DLOCAL_OVERWRITE'
        }
        & $compiler @options (Join-Path $root 'packaging/windows/flowgo.nsi') | Out-Host
        if($LASTEXITCODE -or !(Test-Path -LiteralPath $out -PathType Leaf)){throw 'installer compilation failed'}
        $size=(Get-Item -LiteralPath $out).Length
        if($size -gt 40000000){throw 'installer size exceeds 40 MB'}
        if($Fixture){
            # Sign only synthetic releases. The ephemeral private key never leaves this process.
            $manifest=[ordered]@{
                schema=1
                product='flowGo'
                platform='x86_64-pc-windows-msvc'
                channel='preview'
                version=[int[]]($release.Split('.'))
                bytes=$size
                sha256=(Get-FileHash -LiteralPath $out).Hash.ToLowerInvariant()
                program=(Get-FileHash -LiteralPath $payload).Hash.ToLowerInvariant()
                notices=(Get-FileHash -LiteralPath $notices).Hash.ToLowerInvariant()
                changes='隔离验证安装、离线更新和回退'
                permissions='不增加访问权限'
            }
            $manifest | ConvertTo-Json -Compress | Set-Content -LiteralPath "$out.json" -Encoding utf8NoBOM -NoNewline
            $prefix=[Text.Encoding]::ASCII.GetBytes("flowGo.windows.installer.v1`0")
            $inputBytes=[byte[]]($prefix+[IO.File]::ReadAllBytes("$out.json"))
            $sha256=[Security.Cryptography.HashAlgorithmName]::SHA256
            $pss=[Security.Cryptography.RSASignaturePadding]::Pss
            [IO.File]::WriteAllBytes("$out.sig",$keyPair.SignData($inputBytes,$sha256,$pss))
            if($name -eq 'setup-b'){
                $other=[Security.Cryptography.RSA]::Create(3072)
                try{
                    [IO.File]::WriteAllBytes("$out.foreign",$other.SignData($inputBytes,$sha256,$pss))
                }finally{$other.Dispose()}
            }
        }
        Write-Host "$name $size bytes $((Get-FileHash -LiteralPath $out).Hash)"
    }
    if($Fixture){
        $v=[version]$version
        $next="$($v.Major).$($v.Minor).$($v.Build+1)"
        $bad=Join-Path $folder 'damaged.txt'
        Set-Content -LiteralPath $bad -Value 'fixture' -Encoding ascii
        if($BaselineProgram){
            New-LocalInstaller 'setup-prior' '0.0.99' $notices $prior $priorHelper
        }
        New-LocalInstaller 'setup-a' $version $notices
        New-LocalInstaller 'setup-local' $version $notices
        New-LocalInstaller 'setup-b' $next $notices
        New-LocalInstaller 'damaged' $next $bad
    }elseif($NoticeKey){
        $channel=if(!$env:FLOWGO_RELEASE_CHANNEL){'stable'}else{$env:FLOWGO_RELEASE_CHANNEL}
        if($channel -cnotin 'stable','preview'){throw 'Invalid release channel'}
        # GitHub release assets are flat. The installer keeps its own sidecars for
        # offline verification; flowgo-<channel>.json/.sig is the fixed notice feed.
        $name="flowGo-$version-windows-x64-setup"
        New-LocalInstaller $name $version $notices
        $release=(New-Item -ItemType Directory -Path (Join-Path $folder 'release')).FullName
        $installer=Join-Path $release "$name.exe"
        Move-Item -LiteralPath "$folder/$name.exe" -Destination $installer
        ./scripts/new-release-notice.ps1 -Key $NoticeKey -Installer $installer -Program $program -Notices $notices -Version $version -Changes $Changes -Permissions $Permissions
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
