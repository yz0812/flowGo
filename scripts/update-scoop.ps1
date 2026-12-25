#Requires -Version 7.4
# Write the Scoop manifest for a published portable archive. Does not commit or upload.
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Archive,
    [string]$Out="$PSScriptRoot/../bucket/flowgo.json"
)
$ErrorActionPreference='Stop'
if($Version -notmatch '^\d+\.\d+\.\d+$'){throw 'expected a three-part version'}
# Earlier builds cannot recognize themselves when started through Scoop's junction.
if([version]$Version -lt [version]'0.4.2'){throw 'Scoop requires flowGo 0.4.2 or later'}
if(Test-Path -LiteralPath $Out){
    $published=(Get-Content -Raw -LiteralPath $Out | ConvertFrom-Json).version
    if([version]$published -gt [version]$Version){
        Write-Warning "The manifest already points to the newer version $published"
        return
    }
}
$release='https://github.com/yz0812/flowGo/releases/download'
$name={param($v) "flowGo-$v-windows-x64-portable.zip"}
$manifest=[ordered]@{
    version=$Version
    description='Keyboard launcher with fast local file search and an MCP server for AI agents'
    homepage='https://github.com/yz0812/flowGo'
    license='MIT'
    notes=@(
        'Settings and the index are kept in %LOCALAPPDATA%\flowGo, shared with the installer edition, and survive updates and uninstall.'
        'Quit flowGo from the tray before running: scoop update flowgo'
    )
    architecture=[ordered]@{
        '64bit'=[ordered]@{
            url="$release/v$Version/$(& $name $Version)"
            hash=(Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    # The portable name selects a profile tied to its folder and enables
    # self-replacement. Scoop changes the folder on every update and owns the files.
    pre_install='Rename-Item -LiteralPath "$dir\flowgo-portable.exe" -NewName ''flowgo.exe'''
    post_uninstall=@(
        'if ($cmd -eq ''uninstall'') {'
        '    $run = ''HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'''
        '    $value = (Get-ItemProperty -LiteralPath $run -Name ''flowGo'' -ErrorAction SilentlyContinue).flowGo'
        '    if ($value -like ''*\apps\flowgo\current\flowgo.exe"*'') { Remove-ItemProperty -LiteralPath $run -Name ''flowGo'' }'
        '}'
    )
    bin='flowgo.exe'
    shortcuts=@(,@('flowgo.exe','flowGo'))
    checkver='github'
    autoupdate=[ordered]@{
        architecture=[ordered]@{
            '64bit'=[ordered]@{url="$release/v`$version/$(& $name '$version')"}
        }
        hash=[ordered]@{url='$baseurl/SHA256SUMS.txt'}
    }
}
New-Item -ItemType Directory -Force -Path (Split-Path $Out) | Out-Null
[IO.File]::WriteAllText([IO.Path]::GetFullPath($Out,$PWD.Path),(($manifest | ConvertTo-Json -Depth 8) -replace "`r`n","`n")+"`n")
Write-Host "Scoop manifest $Version"
