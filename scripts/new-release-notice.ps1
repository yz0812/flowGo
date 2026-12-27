#Requires -Version 7.4
# The key is supplied by the caller as a live RSA object and is never exported.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][Security.Cryptography.RSA]$Key,
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$Notices,
    [Parameter(Mandatory)][ValidatePattern('^[0-9]+\.[0-9]+\.[0-9]+$')][string]$Version,
    [Parameter(Mandatory)][string]$Changes,
    [Parameter(Mandatory)][string]$Permissions,
    [switch]$Embed
)
$ErrorActionPreference='Stop'
$public=$Key.ExportParameters($false)
if($Key.KeySize -ne 3072 -or [Convert]::ToHexString($public.Exponent) -cne '010001' -or
    [Convert]::ToHexString($public.Modulus) -ne $env:FLOWGO_RELEASE_MODULUS){
    throw 'The key must match the pinned 3072-bit RSA modulus and exponent 65537'
}
$channel=if(!$env:FLOWGO_RELEASE_CHANNEL){'stable'}else{$env:FLOWGO_RELEASE_CHANNEL}
if($channel -cnotin 'stable','preview'){throw 'Invalid release channel'}
foreach($value in $Changes,$Permissions){
    if(!$value.Trim() -or $value.Length -gt 180 -or $value -match '[\p{Cc}\u202a-\u202e\u2066-\u2069\u200e\u200f]'){
        throw 'Invalid display text'
    }
}
$exe=Get-Item -LiteralPath $Installer
if($exe.Extension -ine '.exe' -or $exe.Length -lt 1 -or $exe.Length -gt 40000000){
    throw 'Invalid installer'
}
$manifest=[ordered]@{
    schema=1
    product='flowGo'
    platform='x86_64-pc-windows-msvc'
    channel=$channel
    version=[uint32[]]$Version.Split('.')
    bytes=$exe.Length
    sha256=(Get-FileHash -LiteralPath $exe.FullName).Hash.ToLowerInvariant()
    program=(Get-FileHash -LiteralPath $Program).Hash.ToLowerInvariant()
    notices=(Get-FileHash -LiteralPath $Notices).Hash.ToLowerInvariant()
    changes=$Changes
    permissions=$Permissions
}
foreach($ext in 'json','sig'){
    if(Test-Path -LiteralPath "$Installer.$ext"){throw 'Refusing to replace a sidecar'}
}
function New-SignedManifest([string]$domain) {
    $bytes=[Text.Encoding]::UTF8.GetBytes(($manifest | ConvertTo-Json -Compress))
    if($bytes.Length -gt 8192){throw 'Notice too large'}
    $prefix=[Text.Encoding]::ASCII.GetBytes("$domain`0")
    $payload=[byte[]]($prefix+$bytes)
    $hash=[Security.Cryptography.HashAlgorithmName]::SHA256
    $padding=[Security.Cryptography.RSASignaturePadding]::Pss
    $signature=$Key.SignData($payload,$hash,$padding)
    if(!$Key.VerifyData($payload,$signature,$hash,$padding)){throw 'Signature verification failed'}
    [pscustomobject]@{Bytes=$bytes;Signature=$signature}
}
if($Embed){
    # Bind the unmodified NSIS image first. A separate signing domain prevents
    # an old detached signature being repurposed as an embedded one.
    $proof=New-SignedManifest 'flowGo.windows.embedded.v1'
    $magic=[Text.Encoding]::ASCII.GetBytes('FGOSIG01')
    $length=[BitConverter]::GetBytes([uint32]$proof.Bytes.Length)
    $total=$exe.Length+$proof.Bytes.Length+$proof.Signature.Length+$length.Length+$magic.Length
    if($total -gt 40000000){throw 'Signed installer exceeds 40 MB'}
    $file=[IO.File]::Open($exe.FullName,[IO.FileMode]::Append)
    try{
        if($file.Length -ne $manifest.bytes){throw 'Installer changed during signing'}
        $file.Write($proof.Bytes)
        $file.Write($proof.Signature)
        $file.Write($length)
        $file.Write($magic)
    }finally{$file.Dispose()}
    # Existing clients and the notice feed expect the digest of the final EXE.
    $manifest.bytes=$total
    $manifest.sha256=(Get-FileHash -LiteralPath $exe.FullName).Hash.ToLowerInvariant()
}
$notice=New-SignedManifest 'flowGo.windows.installer.v1'
foreach($ext in 'json','sig'){
    $file=[IO.File]::Open("$($exe.FullName).$ext",[IO.FileMode]::CreateNew)
    try{
        if($ext -eq 'json'){$file.Write($notice.Bytes)}else{$file.Write($notice.Signature)}
    }finally{$file.Dispose()}
}
