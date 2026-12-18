# PowerShell 7. Run from the workspace root with a populated Cargo cache.
# Assemble review material locally. Never choose a project license or publish.
$ErrorActionPreference='Stop'
$target='x86_64-pc-windows-msvc'
$root=(Resolve-Path "$PSScriptRoot/..").Path
if((Get-Location).Path -ne $root){throw 'run this script at the workspace root'}
$metadata=cargo metadata --locked --offline --format-version 1 --filter-platform $target | ConvertFrom-Json -AsHashtable
if($LASTEXITCODE -ne 0 -or !$metadata.packages){throw 'Cargo metadata unavailable'}
$tree=cargo tree --locked --offline -p flowgo-app --target $target --edges normal,build --prefix none --no-dedupe --format '{p}'
if($LASTEXITCODE -ne 0 -or !$tree){throw 'Cargo graph unavailable'}

# The tree also contains proc-macro and workspace path suffixes. Metadata
# supplies registry identity, so reject ambiguous name and version pairs.
$packages=@{}
foreach($item in $metadata.packages){
    $key="$($item.name) v$($item.version)"
    if($packages.ContainsKey($key)){throw "ambiguous package $key"}
    $packages[$key]=$item
}
$dependencies=@($tree | ForEach-Object {($_ -split ' \(')[0]} | Sort-Object -Unique)
$accesskit=@{
    'accesskit v0.25.2'='f3026222559c7f5f46d8f25cb7404de68eb149f0'
    'accesskit_consumer v0.39.3'='6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8'
    'accesskit_windows v0.35.3'='6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8'
    'accesskit_winit v0.34.3'='6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8'
}
$upstream=@{
    'LICENSE-MIT'='31aa79387f27e730e33d871925e152e35e428031'
    'LICENSE-APACHE'='1b5ec8b78e237b5c3b3d812a7c0a6589d0f7161d'
    'LICENSE.chromium'='a32e00ce6be3620adca152e53734f7de8fda38cf'
}
$extra=Join-Path $root 'packaging/third-party/accesskit'
foreach($name in $upstream.Keys){
    $blob=git hash-object --no-filters -- (Join-Path $extra $name)
    if($LASTEXITCODE -ne 0 -or $blob -cne $upstream[$name]){throw "AccessKit notice mismatch $name"}
}
$folder=Join-Path $root ('target/notices-'+[guid]::NewGuid().ToString('N'))
$files=Join-Path $folder 'texts'
New-Item -ItemType Directory -Path $files | Out-Null
$hashes=@{}
$lines=@(
    '# flowGo 第三方组件和声明'
    ''
    "目标为 $target。范围包括 flowgo-app 的普通依赖、构建依赖和过程宏。"
    '声明按 Cargo 包元数据保留。链接指向原始随包文件或表中指定的上游提交。'
    '同一份原文只存一次，以 SHA-256 命名。此清单供逐项核对。'
    ''
    '| 包与版本 | Cargo 许可声明 | 原文 |'
    '|---|---|---|'
)
$rows=@()
foreach($key in $dependencies){
    $package=$packages[$key]
    if(!$package){throw "unresolved dependency $key"}
    if($metadata.workspace_members -contains $package.id){continue}
    if($package.source -ne 'registry+https://github.com/rust-lang/crates.io-index'){
        throw "unreviewed source for $key"
    }
    if(!$package.license -or $package.license_file){throw "check license metadata for $key"}
    $base=Split-Path -Parent $package.manifest_path
    $source="https://crates.io/crates/$($package.name)/$($package.version)"
    $matchesFiles=@(Get-ChildItem -LiteralPath $base -File -Recurse | Where-Object {
        $_.Name -match '^(?:(?:UN)?LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|THIRD[_-]PARTY|AUTHORS)'
    } | Sort-Object FullName)
    if(!$matchesFiles.Count -and $accesskit.ContainsKey($key)){
        $revision=(Get-Content -LiteralPath (Join-Path $base '.cargo_vcs_info.json') -Raw | ConvertFrom-Json).git.sha1
        if($revision -cne $accesskit[$key] -or $package.repository -ne 'https://github.com/AccessKit/accesskit'){
            throw "AccessKit source changed for $key"
        }
        $source="https://github.com/AccessKit/accesskit/tree/$revision"
        $base=$extra
        $matchesFiles=@(Get-ChildItem -LiteralPath $base -File -Filter 'LICENSE*' | Sort-Object Name)
    }
    if(!$matchesFiles.Count -and $key -ceq 'alloc-stdlib v0.2.4'){
        $revision=(Get-Content -LiteralPath (Join-Path $base '.cargo_vcs_info.json') -Raw | ConvertFrom-Json).git.sha1
        if($revision -cne 'ae42d22078b98549e987d2f03d12df7b984fde47' -or
           $package.repository -cne 'https://github.com/dropbox/rust-alloc-no-stdlib'){
            throw "alloc-stdlib source changed for $key"
        }
        $source="$($package.repository)/tree/$revision"
        $base=Join-Path $root 'packaging/third-party/alloc-stdlib'
        $matchesFiles=@(Get-Item -LiteralPath "$base/LICENSE")
        $blob=git hash-object --no-filters -- $matchesFiles[0].FullName
        if($LASTEXITCODE -or $blob -cne 'cd496ba72eb37e83a44958358d1f89a8a28cbc15'){throw 'alloc-stdlib notice mismatch'}
    }
    # Several Wasmtime crates omit the shared license. Only reuse the main
    # crate's copy when both registry archives identify the same source commit.
    if(!$matchesFiles.Count -and $package.license -eq 'Apache-2.0 WITH LLVM-exception' -and
       $package.name -match '^(cranelift-bitset|pulley-|wasmtime-internal-)'){
        $revision='af889753ac9218cb98eb0ed3ffd5e26ee8650c3e'
        $shared=Split-Path -Parent $packages['wasmtime v51.0.1'].manifest_path
        foreach($dir in $base,$shared){
            if((Get-Content "$dir/.cargo_vcs_info.json" -Raw | ConvertFrom-Json).git.sha1 -cne $revision){throw "revision mismatch $key"}
        }
        $source="https://github.com/bytecodealliance/wasmtime/tree/$revision"
        $base=$shared
        $matchesFiles=@(Get-Item "$base/LICENSE")
    }
    if(!$matchesFiles.Count){throw "missing notices for $key"}
    $dataSource=$null
    if($package.name -eq 'pinyin'){
        $dataBlob=git hash-object --no-filters -- (Join-Path $base 'pinyin-data/pinyin.txt')
        if($LASTEXITCODE -ne 0 -or $dataBlob -cne 'bb57ebf0b82d48b36467fe9998978fba9e81f097'){
            throw 'check pinyin-data revision and notices'
        }
        $license=Get-Item -LiteralPath "$root/packaging/third-party/pinyin-data/LICENSE"
        $licenseBlob=git hash-object --no-filters -- $license.FullName
        if($LASTEXITCODE -ne 0 -or $licenseBlob -cne '8a7780fcc44ad1b545754138b1b3493993eaaccb'){
            throw 'pinyin-data license mismatch'
        }
        $dataSource='https://github.com/mozillazg/pinyin-data/tree/v0.15.0'
        $matchesFiles+=$license
    }
    $notices=@()
    $links=@()
    foreach($file in $matchesFiles){
        if(!($file.Length -gt 0) -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)){
            throw "invalid notice for $key"
        }
        $relative=if($dataSource -and $file.FullName -eq $license.FullName){
            'pinyin-data/LICENSE'
        }else{
            $file.FullName.Substring($base.Length+1).Replace('\','/')
        }
        $digest=(Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $output=Join-Path $files "$digest.txt"
        if(!$hashes.ContainsKey($digest)){
            Copy-Item -LiteralPath $file.FullName -Destination $output
            if((Get-FileHash -LiteralPath $output).Hash -ne $digest){throw 'notice copy mismatch'}
            $hashes[$digest]=$true
        }
        $notices+=[ordered]@{file=$relative; sha256=$digest}
        $links+="[$relative](texts/$digest.txt)"
    }
    $row=[ordered]@{name=$package.name;version=$package.version;license=$package.license;source=$source;notices=$notices}
    if($dataSource){
        $row.data=$dataSource
        $links+="[数据来源]($dataSource)"
    }
    $rows+=$row
    $lines+="| [$key]($source) | $($package.license) | $($links -join ' · ') |"
}
if(!$rows.Count){throw 'empty third-party report'}
$report=[ordered]@{format=1;target=$target;package='flowgo-app';edges='normal,build';packages=$rows}
$report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath "$folder/manifest.json" -Encoding utf8NoBOM
$lines | Set-Content -LiteralPath "$folder/THIRD-PARTY.md" -Encoding utf8NoBOM
# A single installed text file is easier to validate during an offline swap.
# Include the raw bytes of every notice once. HTML from the Rust distribution
# remains inert text here. A review can compare every section byte for byte.
$nsis=Get-Item -LiteralPath "$root/packaging/third-party/nsis/COPYING"
$blob=git hash-object --no-filters -- $nsis.FullName
if($LASTEXITCODE -or $blob -cne '2eb41cc7dae4348be02a1b26b5b308b46f1f94d2'){throw 'NSIS COPYING mismatch'}
$sysroot=rustc --print sysroot
if($LASTEXITCODE -or !$sysroot){throw 'Rust sysroot unavailable'}
$rustVersion=rustc --version
if($LASTEXITCODE -or !$rustVersion){throw 'Rust version unavailable'}
$rustDocs=Join-Path $sysroot 'share/doc/rust'
$rustFiles=@(Get-Item -LiteralPath "$rustDocs/COPYRIGHT-library.html")
$rustFiles+=@(Get-ChildItem -LiteralPath "$rustDocs/licenses" -File -Filter '*.txt' | Sort-Object Name)
if($rustFiles.Name -cnotcontains 'MIT.txt' -or $rustFiles.Name -cnotcontains 'Apache-2.0.txt'){
    throw 'install the documentation for the active Rust toolchain before packaging'
}
$sections=[ordered]@{}
foreach($hash in ($hashes.Keys | Sort-Object)){
    $sections["Cargo $hash"]=Get-Item -LiteralPath "$files/$hash.txt"
}
$sections['NSIS 3.13 COPYING (https://github.com/NSIS-Dev/nsis/tree/v313)']=$nsis
$sections['Lobe Icons 2.13.0 (https://github.com/lobehub/lobe-icons)']=Get-Item -LiteralPath "$root/crates/flowgo-ui/assets/agents/LICENSE"
foreach($file in $rustFiles){
    $sections["Rust $($file.Name)"]=$file
}
$encoding=[Text.UTF8Encoding]::new($false,$true)
$stream=[IO.File]::Open((Join-Path $folder 'THIRD-PARTY.txt'),[IO.FileMode]::CreateNew,[IO.FileAccess]::Write)
try {
    function Write-NoticeLine([string]$line) {
        $bytes=$encoding.GetBytes($line+"`r`n")
        $stream.Write($bytes,0,$bytes.Length)
    }
    Write-NoticeLine 'flowGo | 第三方组件及声明 | Third-party notices'
    Write-NoticeLine "Windows x64 / $rustVersion / NSIS 3.13 (w64devkit build, zlib)"
    Write-NoticeLine '按 SHA-256 查找对应的 Cargo 原文。末尾附安装组件及 Rust 标准库材料。'
    Write-NoticeLine '包含构建依赖和工具链提供的完整声明，部分组件仅在构建或其他平台上使用。'
    foreach($row in $rows){
        Write-NoticeLine "`r`n$($row.name) $($row.version)    $($row.license)"
        Write-NoticeLine $row.source
        if($row.data){Write-NoticeLine $row.data}
        foreach($notice in $row.notices){
            Write-NoticeLine "  $($notice.sha256)    $($notice.file)"
        }
    }
    foreach($section in $sections.GetEnumerator()){
        $file=$section.Value
        if(!$file.Length -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'invalid notice'}
        $bytes=[IO.File]::ReadAllBytes($file.FullName)
        if($encoding.GetString($bytes).Contains([char]0)){throw "binary notice $($section.Key)"}
        $sha=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
        if($section.Key.StartsWith('Cargo ') -and $section.Key -cne "Cargo $sha"){throw 'notice hash mismatch'}
        Write-NoticeLine "`r`n===== $($section.Key) ====="
        Write-NoticeLine "SHA-256 $sha   $($bytes.Length) bytes"
        $stream.Write($bytes,0,$bytes.Length)
        Write-NoticeLine ''
    }
    if($stream.Length -gt 4MB){throw 'installer notice limit exceeded'}
}finally{
    $stream.Dispose()
}
Write-Host "collected $($rows.Count) packages and $($hashes.Count) distinct texts"
Write-Output $folder
