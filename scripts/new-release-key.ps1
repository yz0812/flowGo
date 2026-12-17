#Requires -Version 7.4
# Creates the release signing key once. The private key is written only to the
# chosen file outside the repository; the public modulus is printed for pinning.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
$target=[IO.Path]::GetFullPath($Out)
if($target.StartsWith($root+[IO.Path]::DirectorySeparatorChar,[StringComparison]::OrdinalIgnoreCase)){
    throw 'Keep the private key outside the repository'
}
if(Test-Path -LiteralPath $target){throw 'Refusing to replace an existing key file'}
$key=[Security.Cryptography.RSA]::Create(3072)
try{
    $public=$key.ExportParameters($false)
    if([Convert]::ToHexString($public.Exponent) -cne '010001'){throw 'unexpected RSA exponent'}
    $file=[IO.File]::Open($target,[IO.FileMode]::CreateNew)
    try{
        $bytes=[Text.Encoding]::ASCII.GetBytes($key.ExportPkcs8PrivateKeyPem())
        $file.Write($bytes)
    }finally{$file.Dispose()}
    $modulus=[Convert]::ToHexString($public.Modulus)
    Write-Host "Private key: $target"
    Write-Host 'Store it as the GitHub secret FLOWGO_RELEASE_KEY and the modulus as the variable FLOWGO_RELEASE_MODULUS:'
    Write-Host "  Get-Content -Raw `"$target`" | gh secret set FLOWGO_RELEASE_KEY"
    Write-Host "  gh variable set FLOWGO_RELEASE_MODULUS --body $modulus"
    Write-Output $modulus
}finally{$key.Dispose()}
