#Requires -Version 7.4
# Local Windows x64 builds only. Does not start the installer or publish files.
param([switch]$Fixture)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
if((Get-Location).Path -ne $root){throw 'run at workspace root'}
$compiler=(Get-Command makensis.exe -CommandType Application).Source
$version=(cargo metadata --no-deps --locked --offline --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq 'flowgo-app' | Select-Object -ExpandProperty version
if($LASTEXITCODE -or $version -notmatch '^\d+\.\d+\.\d+$'){throw 'expected a three-part version'}
$id=[guid]::NewGuid().ToString('N')
$prefix=if($Fixture){'deploy'}else{'package'}
$folder=Join-Path $root "target/$prefix-$id"
New-Item -ItemType Directory -Path $folder -ErrorAction Stop | Out-Null
$features=@()
if($Fixture){
    New-Item -ItemType Directory -Path "$folder/Local","$folder/TestMenu" | Out-Null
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
    try {
        $env:FLOWGO_PACKAGE_PROGRAM=(Get-FileHash -LiteralPath $program).Hash.ToLowerInvariant()
        $env:FLOWGO_PACKAGE_NOTICES=(Get-FileHash -LiteralPath $notices).Hash.ToLowerInvariant()
        if($Fixture){
            $env:FLOWGO_TEST_PACKAGE=$folder
            $keyPair=[Security.Cryptography.RSA]::Create(3072)
            $publicKey=$keyPair.ExportParameters($false)
            if([Convert]::ToHexString($publicKey.Exponent) -cne '010001'){throw 'unexpected RSA exponent'}
            $env:FLOWGO_TEST_PUBLISHER=[Convert]::ToHexString($publicKey.Modulus)
        }
        cargo build --locked --offline --release -q -j1 -p flowgo-app --bin flowgo-maintenance @features
        if($LASTEXITCODE){throw 'maintenance build failed'}
        Copy-Item -LiteralPath "$root/target/release/flowgo-maintenance.exe" -Destination $helper
    }finally{
        foreach($key in $envBackup.Keys){[Environment]::SetEnvironmentVariable($key,$envBackup[$key])}
    }
    function New-LocalInstaller([string]$name,[string]$release,[string]$materials){
        $out=Join-Path $folder "$name.exe"
        $options=@('-V2','-WX','-NOCD','-INPUTCHARSET','UTF8',"-DOUTPUT=$out","-DHELPER=$helper",
                   "-DPROGRAM=$program","-DNOTICES=$materials","-DVERSION=$release")
        if($Fixture){$options+="-DTESTROOT=$folder"}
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
                program=(Get-FileHash -LiteralPath $program).Hash.ToLowerInvariant()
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
        New-LocalInstaller 'setup-a' $version $notices
        New-LocalInstaller 'setup-b' $next $notices
        New-LocalInstaller 'damaged' $next $bad
    }else{
        New-LocalInstaller "flowGo-$version-x64-local-unsigned" $version $notices
    }
    Write-Output $folder
}finally{
    if($keyPair){$keyPair.Dispose()}
}
