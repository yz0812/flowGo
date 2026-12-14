#Requires -Version 7.4
# Archive only the named files. Never collect the directory the app runs from.
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
if((Get-Location).Path -ne $root){throw 'run at workspace root'}
$version=(cargo metadata --no-deps --locked --offline --format-version 1 | ConvertFrom-Json).packages |
    Where-Object name -eq 'flowgo-app' | Select-Object -ExpandProperty version
if($LASTEXITCODE -or $version -notmatch '^\d+\.\d+\.\d+$'){throw 'invalid version'}
cargo build --locked --offline --release -q -j1 -p flowgo-app --bin flowgo
if($LASTEXITCODE){throw 'build failed'}
$folder=Join-Path $root ('target/portable-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$program=Join-Path $folder 'flowgo-portable.exe'
$notices=Join-Path $folder 'THIRD-PARTY.txt'
$info=Join-Path $folder 'PORTABLE.md'
Copy-Item -LiteralPath "$root/target/release/flowgo.exe" -Destination $program
Copy-Item -LiteralPath (Join-Path (./scripts/collect-notices.ps1) 'THIRD-PARTY.txt') -Destination $notices
Copy-Item -LiteralPath "$root/packaging/windows/PORTABLE.md" -Destination $info
$archive=Join-Path $folder "flowGo-$version-x64-portable-local-unsigned.zip"
Compress-Archive -LiteralPath $program,$notices,$info -DestinationPath $archive -CompressionLevel Optimal
Write-Host "portable $((Get-Item $archive).Length) bytes $((Get-FileHash $archive).Hash)"
Write-Output $archive
