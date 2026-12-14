# Check literal UI keys as well as the paired catalog tests in Rust.
$uiSource = Join-Path $PSScriptRoot '../crates/flowgo-ui/src'
$catalog = Get-Content -LiteralPath (Join-Path $uiSource 'language.rs') -Raw
$keys = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
# Keep Rust escapes in both the catalog and the caller, e.g. content:\"keyword\".
$literal = '"((?:\\.|[^"\\\r\n])+)"'
function Assert-FlowVariables([string]$zh,[string]$en) {
    # Match named slots, format specifiers and escaped literal braces.
    $token = '\{\{|\}\}|\{[^{}]+\}'
    $left = ([regex]::Matches($zh,$token).Value | Sort-Object -CaseSensitive) -join '|'
    $right = ([regex]::Matches($en,$token).Value | Sort-Object -CaseSensitive) -join '|'
    if ($left -cne $right) {throw "Template mismatch for $zh ($left vs $right)"}
}
foreach ($pair in [regex]::Matches($catalog, '(?m)^\s*' + $literal + '\s*=>\s*' + $literal)) {
    if (!$keys.Add($pair.Groups[1].Value)) { throw "Duplicate translation for $($pair.Groups[1].Value)" }
    if ($pair.Value.Contains('{')) { Assert-FlowVariables $pair.Groups[1].Value $pair.Groups[2].Value }
}
if (!$keys.Count) { throw 'Empty language catalog' }
$messages = [regex]::Matches($catalog, '(?m)^message!\([^\r\n"]*' + $literal + '\s*,\s*' + $literal + '\s*\);')
if (!$messages.Count -or $messages.Count -ne [regex]::Matches($catalog,'(?m)^message!\(').Count) {throw 'Unrecognized dynamic message syntax'}
foreach ($pair in $messages) { Assert-FlowVariables $pair.Groups[1].Value $pair.Groups[2].Value }
$desktopSource = Join-Path $PSScriptRoot '../crates/flowgo-app/src'
foreach ($source in Get-ChildItem -LiteralPath $uiSource,$desktopSource -Filter '*.rs' -File -Recurse) {
    $rust = Get-Content -LiteralPath $source.FullName -Raw
    foreach ($call in [regex]::Matches($rust, '(?:\btr\(|\bkey:)\s*' + $literal)) {
        $key = $call.Groups[1].Value
        if ($key -match '\p{IsCJKUnifiedIdeographs}' -and !$keys.Contains($key)) { throw "Missing translation in $($source.Name) for $key" }
    }
}
$searchSource = Join-Path $PSScriptRoot '../crates/flowgo-search/src'
foreach ($source in Get-ChildItem -LiteralPath $searchSource -Filter '*.rs' -File -Recurse) {
    $rust = Get-Content -LiteralPath $source.FullName -Raw
    foreach ($call in [regex]::Matches($rust, '\b(?:warning|label)\(\s*"([^"\r\n]+)"')) {
        if (!$keys.Contains($call.Groups[1].Value)) { throw "Missing search label in $($source.Name) for $($call.Groups[1].Value)" }
    }
}
# These modules also pass static reasons through Result, status or worker messages.
$reasonSources = @(
    'flowgo-tools/src/lib.rs'
    'flowgo-tools/src/color.rs'
    'flowgo-tools/src/text.rs'
    'flowgo-tools/src/time.rs'
    'flowgo-tools/src/units.rs'
    'flowgo-core/src/launch/template.rs'
    'flowgo-core/src/applications/rules.rs'
    'flowgo-actions/src/batch.rs'
    'flowgo-actions/src/profile.rs'
    'flowgo-files/src/query/syntax.rs'
    'flowgo-files/src/text.rs'
    'flowgo-app/src/desktop/arguments.rs'
    'flowgo-app/src/desktop/batch.rs'
    'flowgo-app/src/desktop/clipboard/worker.rs'
    'flowgo-app/src/desktop/files/browse.rs'
    'flowgo-app/src/desktop/quick.rs'
    'flowgo-app/src/desktop/task_windows.rs'
    'flowgo-app/src/desktop/update.rs'
    'flowgo-ui/src/settings/sources.rs'
    'flowgo-ui/src/settings/sources/single.rs'
    'flowgo-ui/src/settings/sources/status.rs'
    'flowgo-ui/src/settings/version/update.rs'
)
foreach ($relative in $reasonSources) {
    $rust = Get-Content -LiteralPath (Join-Path $PSScriptRoot "../crates/$relative") -Raw
    # Unit names are accepted user input. Only the converter emits UI errors.
    if ($relative -eq 'flowgo-tools/src/units.rs') { $rust = ($rust -split 'pub\(super\) fn convert\(',2)[1] }
    $production = ($rust -split '(?m)^\s*(?:mod tests\s*\{|#\[test\])', 2)[0]
    foreach ($match in [regex]::Matches($production, $literal)) {
        $key = $match.Groups[1].Value
        if ($key -match '\p{IsCJKUnifiedIdeographs}' -and !$keys.Contains($key)) {
            throw "Missing translation in $relative for $key"
        }
    }
}
Write-Output "Checked literal UI keys against $($keys.Count) language pairs and $($messages.Count) dynamic messages"
