# Check literal UI keys as well as the paired catalog tests in Rust.
$uiSource = Join-Path $PSScriptRoot '../crates/flowgo-ui/src'
$catalog = Get-Content -LiteralPath (Join-Path $uiSource 'language.rs') -Raw
$keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach ($pair in [regex]::Matches($catalog, '(?m)^\s*"([^"\r\n]+)"\s*=>\s*"[^"\r\n]+"')) {
    [void]$keys.Add($pair.Groups[1].Value)
}
if (!$keys.Count) { throw 'Empty language catalog' }
$desktopSource = Join-Path $PSScriptRoot '../crates/flowgo-app/src'
foreach ($source in Get-ChildItem -LiteralPath $uiSource,$desktopSource -Filter '*.rs' -File -Recurse) {
    $rust = Get-Content -LiteralPath $source.FullName -Raw
    foreach ($call in [regex]::Matches($rust, '\btr\(\s*"([^"\r\n]*\p{IsCJKUnifiedIdeographs}[^"\r\n]*)"')) {
        $key = $call.Groups[1].Value
        if (!$keys.Contains($key)) { throw "Missing translation in $($source.Name) for $key" }
    }
}
$searchSource = Join-Path $PSScriptRoot '../crates/flowgo-search/src'
foreach ($source in Get-ChildItem -LiteralPath $searchSource -Filter '*.rs' -File -Recurse) {
    $rust = Get-Content -LiteralPath $source.FullName -Raw
    foreach ($call in [regex]::Matches($rust, '\bwarning\(\s*"([^"\r\n]+)"')) {
        if (!$keys.Contains($call.Groups[1].Value)) { throw "Missing search warning in $($source.Name) for $($call.Groups[1].Value)" }
    }
}
Write-Output "Checked literal UI keys against $($keys.Count) language pairs"
