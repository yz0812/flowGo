# Loaded by test-desktop.ps1 -Mcp. All credentials belong to the isolated fixture.
function Get-FlowControls([IntPtr]$window){
    $node=[System.Windows.Automation.AutomationElement]::FromHandle($window)
    $node.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
}
function Set-FlowControl([IntPtr]$window,[string]$label,[string]$value){
    foreach($control in (Get-FlowControls $window)){
        if($control.Current.Name -ne $label){continue}
        $pattern=$null
        if($value){
            if(!$control.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern,[ref]$pattern)){continue}
            $pattern.SetValue($value)
        }elseif($control.TryGetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern,[ref]$pattern)){
            try { $pattern.Toggle() } catch {throw "Toggle failed for $label at $($MyInvocation.ScriptLineNumber)"}
        }elseif($control.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern,[ref]$pattern)){
            $pattern.Select()
        }elseif($control.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern)){
            $pattern.Invoke()
        }else{continue}
        Start-Sleep -Milliseconds 350
        return
    }
    throw "missing control $label"
}
function Invoke-FlowRpc($relay,$message){
    $relay.StandardInput.WriteLine(($message|ConvertTo-Json -Depth 10 -Compress))
    $relay.StandardInput.Flush()
    $read=$relay.StandardOutput.ReadLineAsync()
    if(!$read.Wait(5000) -or !$read.Result){throw 'stdio response missing'}
    $read.Result | ConvertFrom-Json
}
function Wait-FlowResult([scriptblock]$condition){
    $timer=[System.Diagnostics.Stopwatch]::StartNew()
    while(!(& $condition)){
        if($timer.Elapsed.TotalSeconds -gt 6){throw 'fixture request timed out'}
        Start-Sleep -Milliseconds 90
    }
}
function Test-FlowAgentSettings($settings,$info,$endpoint){
    Invoke-FlowButton $settings '创建授权'
    Set-FlowControl $settings '客户端名称' 'agent-fixture'
    Set-FlowControl $settings '软件管理'
    Invoke-FlowButton $settings '生成一次凭据'
    $key=Get-FlowControls $settings | ForEach-Object { $_.Current.Name } | Where-Object { $_ -cmatch '^fg_[0-9a-f]{64}$' } | Select-Object -First 1
    if(!$key){throw 'software grant without folders failed'}
    Invoke-FlowButton $settings '立即隐藏'
    $headers=@{Authorization="Bearer $key";'MCP-Protocol-Version'='2025-11-25'}
    $get=@{jsonrpc='2.0';id=71;method='tools/call';params=@{name='get_settings';arguments=@{}}}
    $initial=Invoke-RestMethod -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body ($get|ConvertTo-Json -Depth 6 -Compress) -NoProxy -TimeoutSec 5
    $v=$initial.result.structuredContent.version
    if(!$v){throw 'HTTP settings unavailable'}
    $info.Environment['FLOWGO_MCP_TOKEN']=$key
    $client=[System.Diagnostics.Process]::Start($info)
    try{
        $init=Invoke-FlowRpc $client @{jsonrpc='2.0';id=1;method='initialize';params=@{protocolVersion='2025-11-25'}}
        $list=(Invoke-FlowRpc $client @{jsonrpc='2.0';id=72;method='tools/list'}).result.tools
        if($list.Count -ne 7 -or 'read_file' -in $list.name -or 'update_settings' -notin $list.name){throw 'software tool scope mismatch'}
        $change=@{jsonrpc='2.0';id=73;method='tools/call';params=@{name='update_settings';arguments=@{version=$v;columns=5;dry_run=$true}}}
        $preview=(Invoke-FlowRpc $client $change).result.structuredContent
        if($preview.applied -ne $false -or $preview.version -ne $v){throw 'preview changed settings'}
        $change.params.arguments.dry_run=$false
        $result=(Invoke-FlowRpc $client $change).result.structuredContent
        if(!$result.applied -or $result.version -eq $v){throw "direct edit failed $($result.code)"}
        $current=(Invoke-FlowRpc $client $get).result.structuredContent
        if($current.settings.columns -ne 5){throw 'edit was not visible'}
        $change.params.arguments=@{version=$current.version;windows=$true;columns=6}
        $client.StandardInput.WriteLine(($change|ConvertTo-Json -Compress -Depth 8))
        $client.StandardInput.Flush()
        Wait-FlowResult { Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '仅允许本次变更' } }
        Invoke-FlowButton $settings '拒绝'
        $answer=$client.StandardOutput.ReadLineAsync()
        if(!$answer.Wait(4500) -or ($answer.Result|ConvertFrom-Json).result.structuredContent.code -ne 'REVIEW_DENIED'){throw 'sensitive edit denial failed'}
        if((Invoke-FlowRpc $client $get).result.structuredContent.settings.columns -ne 5){throw 'rejected batch changed settings'}
        $change.id=74
        $client.StandardInput.WriteLine(($change|ConvertTo-Json -Compress -Depth 8))
        $client.StandardInput.Flush()
        Wait-FlowResult { Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '仅允许本次变更' } }
        Invoke-FlowButton $settings '允许本次'
        $answer=$client.StandardOutput.ReadLineAsync()
        if(!$answer.Wait(4500) -or !($answer.Result|ConvertFrom-Json).result.structuredContent.applied){throw 'sensitive edit approval failed'}
        $stored=(Get-Content -Raw -LiteralPath "$root/flowGo/config/settings.json"|ConvertFrom-Json).preferences
        if(!$stored.search.windows){throw 'approved edit not persisted'}
        $conflict=(Invoke-FlowRpc $client $change).result.structuredContent
        if($conflict.code -ne 'VERSION_CONFLICT'){throw 'stale edit was accepted'}
        Invoke-FlowButton $settings '撤权'
        Invoke-FlowButton $settings '确认'
        if(!$client.WaitForExit(4500)){throw 'agent session still active'}
        Write-Output 'MCP folder-free agent, preview, direct edit, denial, approval, persistence and conflict passed'
    }finally{
        if(!$client.HasExited){$client.Kill()}
        $client.Dispose()
    }
}
function Test-FlowTemplatePreview([IntPtr]$settings,[string]$endpoint,[string]$fixtureKey){
    # Inspect the preview through the isolated window. Never touch the clipboard.
    foreach($transport in 'HTTP 回环模板','stdio 管道模板'){
        if($transport -eq 'stdio 管道模板'){Set-FlowControl $settings $transport}
        foreach($client in '通用','Codex','Claude Code','Cursor','Antigravity','Pi','OpenCode'){
            Set-FlowControl $settings $client
            $names=@(Get-FlowControls $settings | ForEach-Object {$_.Current.Name})
            $body=$names -join "`n"
            if($body.Contains($fixtureKey)){throw 'Fixture credential visible in diagnostics'}
            foreach($label in '配置模板预览','复制配置模板','停止服务','全部撤权','返回服务管理'){
                if($label -notin $names){throw "Missing diagnostics control $label"}
            }
            $marker=switch($client){
                '通用' {'<PLACEHOLDER_TOKEN>'}
                'Codex' {'[mcp_servers.flowgo]'}
                'Claude Code' {'${FLOWGO_MCP_TOKEN}'}
                'Antigravity' {'<PLACEHOLDER_TOKEN>'}
                'Pi' {'${FLOWGO_MCP_TOKEN}'}
                'OpenCode' {'{env:FLOWGO_MCP_TOKEN}'}
                'Cursor' {'${env:FLOWGO_MCP_TOKEN}'}
            }
            $pipe=$transport -eq 'stdio 管道模板'
            if(!$body.Contains($marker) -or $body.Contains('--mcp-stdio') -ne $pipe -or
                $body.Contains($endpoint) -eq $pipe){
                throw "Unexpected configuration in $transport for $client"
            }
        }
    }
    Write-Output 'Verified 14 template previews with no fixture credential exposed'
}
function Measure-FlowTransport([string]$name,[scriptblock]$request){
    # Time the complete client round trip including PowerShell response decoding.
    for($round=1;$round -le 3;$round++){
        $samples=[System.Collections.Generic.List[double]]::new()
        $timer=[System.Diagnostics.Stopwatch]::new()
        for($i=0;$i -lt 220;$i++){
            $timer.Restart()
            $answer=& $request
            $timer.Stop()
            if($answer.result.isError -ne $false -or $answer.result.structuredContent.count -ne 1){
                throw "$name query mismatch, round $round"
            }
            if($i -ge 20){$samples.Add($timer.Elapsed.TotalMilliseconds)}
        }
        $samples.Sort()
        Write-Output ("{0} round {1}, n=200, P50={2:F2} ms, P95={3:F2} ms, P99={4:F2} ms" -f $name,$round,$samples[99],$samples[189],$samples[197])
    }
}
function Assert-FlowMcpNoPlaintext([string]$token){
    # Agent configs outside flowGo intentionally contain plaintext. This is not a DPAPI test.
    foreach($file in (Get-ChildItem -LiteralPath "$root/flowGo" -File -Recurse -Force)){
        if([System.IO.File]::ReadAllText($file.FullName).Contains($token)){throw 'plaintext MCP credential in flowGo data'}
    }
}
function Restart-FlowMcpFixture([IntPtr]$window,[string]$phase,[string]$token){
    Invoke-FlowButton $window '常规'
    Invoke-FlowButton $window '彻底退出 flowGo'
    if(!$app.WaitForExit(5000) -or $app.ExitCode -ne 0){throw "shutdown failed before $phase"}
    Assert-FlowMcpNoPlaintext $token
    # Keep the outer test-desktop.ps1 cleanup and Find-FlowWindow on the current process.
    $script:app=Start-Process -FilePath $exe -ArgumentList '--settings' -PassThru -WindowStyle Hidden -Environment $envTest -RedirectStandardError "$root/mcp-$phase.err"
    $window=Find-FlowWindow 'flowGo 设置'
    Invoke-FlowButton $window 'MCP'
    return $window
}
function Test-FlowMcp([IntPtr]$settings){
    $probe=[System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback,0)
    $probe.Start()
    $port=$probe.LocalEndpoint.Port
    $probe.Stop()
    Set-FlowControl $settings '保留文件变更历史'
    Wait-FlowResult {
        if(Test-Path -LiteralPath $cache){
            $stored=Get-Content -Raw -LiteralPath $cache | ConvertFrom-Json -AsHashtable
            $coverage=if($stored.version -eq 2){$stored.coverage[0]}else{$stored.view.coverage[0]}
            $stored.scope.history -and $coverage.phase -eq 'Ready'
        }
    }
    Invoke-FlowButton $settings 'MCP'
    if(!(Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '启动服务' })){throw 'MCP enabled on fresh profile'}
    Set-FlowControl $settings '本机端口' "$port"
    Set-FlowControl $settings '两者'
    Invoke-FlowButton $settings '启动服务'
    if(!(Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '停止服务' })){throw 'server did not start'}
    $configs=@('.codex/config.toml','.claude.json','.cursor/mcp.json')
    for($i=0;$i -lt $configs.Count;$i++){
        Invoke-FlowButton $settings '创建授权'
        Set-FlowControl $settings '客户端名称' "install-$i"
        Invoke-FlowButton $settings '生成一次凭据'
        Invoke-FlowButton $settings '立即隐藏'
        Invoke-FlowButton $settings '详情'
        if($i -eq 0){Save-FlowWindow $settings 'mcp-grant-details'}
        Set-FlowControl $settings '客户端名称' "cancel-$i"
        Invoke-FlowButton $settings '取消'
        Invoke-FlowButton $settings '详情'
        Set-FlowControl $settings '客户端名称' "updated-$i"
        Invoke-FlowButton $settings '保存授权'
        if(!(Get-FlowControls $settings | Where-Object { $_.Current.Name -like "updated-$i*" })){throw 'Grant update failed'}
        Invoke-FlowButton $settings '安装到 AI Agent'
        Invoke-FlowButton $settings '选择'
        Invoke-FlowButton $settings '详情'
        Set-FlowControl $settings '软件管理'
        Invoke-FlowButton $settings '保存授权'
        $labels = Get-FlowControls $settings | ForEach-Object { $_.Current.Name }
        if($i -eq 0){Save-FlowWindow $settings 'mcp-install'}
        foreach($client in 'Codex','Claude Code','Cursor','Antigravity','Pi','OpenCode'){
            if($labels -notcontains $client){throw "Missing install target $client"}
        }
        $path=[IO.Path]::GetFullPath((Join-Path $root $configs[$i]))
        if($labels -notcontains $path){throw 'Refusing to install outside the fixture'}
        Invoke-FlowButton $settings '安装' $i
        $config=Get-Content -LiteralPath $path -Raw
        $endpoint="http://127.0.0.1:$port/mcp"
        if(!$config.Contains($endpoint) -or $config -cnotmatch 'Bearer fg_[0-9a-f]{64}'){
            throw 'Missing endpoint or credential'
        }
        $headers=@{Authorization=$Matches[0];'MCP-Protocol-Version'='2025-11-25'}
        $request='{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
        $reply=Invoke-RestMethod -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body $request -NoProxy -TimeoutSec 5
        if($reply.result.tools.name -contains 'count' -or $reply.result.tools.name -notcontains 'get_settings'){throw 'Installed credential failed'}
        Invoke-FlowButton $settings '返回服务管理'
        Invoke-FlowButton $settings '撤权'
        Invoke-FlowButton $settings '确认'
    }
    Invoke-FlowButton $settings '创建授权'
    Set-FlowControl $settings '客户端名称' 'fixture'
    Set-FlowControl $settings '文件搜索'
    Set-FlowControl $settings '正文权限'
    Set-FlowControl $settings '逐次审核'
    Invoke-FlowButton $settings '生成一次凭据'
    $key=Get-FlowControls $settings | ForEach-Object { $_.Current.Name } | Where-Object { $_ -cmatch '^fg_[0-9a-f]{64}$' } | Select-Object -First 1
    if(!$key){throw 'fixture key unavailable'}
    Invoke-FlowButton $settings '立即隐藏'
    if(Get-FlowControls $settings | Where-Object { $_.Current.Name -eq $key }){throw 'credential still visible'}
    $headers=@{Authorization="Bearer $key";'MCP-Protocol-Version'='2025-11-25'}
    $endpoint="http://127.0.0.1:$port/mcp"
    $message=@{jsonrpc='2.0';id=2;method='tools/call';params=@{name='count';arguments=@{folder=(Join-Path $root 'Project');pattern='ext:rs'}}}
    $data=$message|ConvertTo-Json -Compress -Depth 8
    Invoke-FlowButton $settings '停止服务'
    Invoke-FlowButton $settings '确认'
    foreach($phase in 'stopped','restart-off'){
        if($phase -eq 'restart-off'){$settings=Restart-FlowMcpFixture $settings $phase $key}
        if(!(Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '启动服务' })){throw "MCP still enabled at $phase"}
        $probe=[System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback,$port)
        try{$probe.Start()}finally{$probe.Stop()}
    }
    # Do not reselect either transport, re-enter the port or issue a new grant.
    Invoke-FlowButton $settings '启动服务'
    $list='{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
    $reply=Invoke-RestMethod -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body $list -NoProxy -TimeoutSec 5
    if($reply.result.tools.name -notcontains 'count'){throw 'grant unavailable after manual start'}
    $settings=Restart-FlowMcpFixture $settings 'restart-on' $key
    Wait-FlowResult { Get-FlowControls $settings | Where-Object { $_.Current.Name -eq '停止服务' } }
    # The restored listener can accept requests before the index is ready.
    Wait-FlowResult {
        $call=Invoke-RestMethod -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body $data -NoProxy -TimeoutSec 5
        $call.result.structuredContent.count -eq 1
    }
    $info=[System.Diagnostics.ProcessStartInfo]::new($exe)
    $info.ArgumentList.Add('--mcp-stdio')
    $info.WindowStyle=[System.Diagnostics.ProcessWindowStyle]::Hidden
    $info.CreateNoWindow=$true
    $info.UseShellExecute=$false
    $info.RedirectStandardInput=$true
    $info.RedirectStandardOutput=$true
    $info.RedirectStandardError=$true
    $info.StandardInputEncoding=[System.Text.UTF8Encoding]::new($false)
    $info.StandardOutputEncoding=[System.Text.UTF8Encoding]::new($false)
    $info.Environment['LOCALAPPDATA']=$root
    $info.Environment['FLOWGO_MCP_TOKEN']=$key
    $relay=[System.Diagnostics.Process]::Start($info)
    try{
        $init=Invoke-FlowRpc $relay @{jsonrpc='2.0';id=1;method='initialize';params=@{protocolVersion='2025-11-25';capabilities=@{};clientInfo=@{name='fixture';version='1'}}}
        if($init.result.serverInfo.name -ne 'flowGo'){throw 'initialize failed'}
        $call=Invoke-FlowRpc $relay $message
        if($call.result.structuredContent.count -ne 1){throw 'stdio count mismatch'}
        if($McpLoad){
            $scopeProbe=@{jsonrpc='2.0';id=6;method='tools/call';params=@{
                name='count';arguments=@{folder=(Join-Path $root 'Project');pattern='ext:flowbench'}}}
            $answer=Invoke-FlowRpc $relay $scopeProbe
            if($answer.result.isError -ne $false -or $answer.result.structuredContent.count -ne 10000){
                throw 'large fixture missing rows or counted the excluded subtree'
            }
            Write-Output "MCP dataset=10000 Chinese=2500 excluded=1 entries=$expectedEntries history=true"
        }
        if($MeasureMcp){
            Measure-FlowTransport 'HTTP' {
                $message.id=1000*$round+$i
                $payload=$message|ConvertTo-Json -Compress -Depth 8
                Invoke-RestMethod -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body $payload -NoProxy -TimeoutSec 5
            }
            Measure-FlowTransport 'stdio' {
                $message.id=1000*$round+$i
                Invoke-FlowRpc $relay $message
            }
        }
        if($McpLoad){
            $app.Refresh()
            $relay.Refresh()
            $commit=$app.PrivateMemorySize64+$relay.PrivateMemorySize64
            $cacheSize=(Get-Item -LiteralPath $cache).Length
            Write-Output "MCP after queries private_commit_B=$commit desktop_B=$($app.PrivateMemorySize64) relay_B=$($relay.PrivateMemorySize64) cache_B=$cacheSize"
        }
        $message.id=3
        $message.params=@{name='read_file';arguments=@{path=(Join-Path $root 'Project/src/main.rs')}}
        $denied=Invoke-FlowRpc $relay $message
        if($denied.result.structuredContent.code -ne 'TOOL_DISABLED'){throw 'unexpected content access'}
        $operation=$denied.result.structuredContent.operation
        if($operation -cnotmatch '^[a-f0-9]{32}$'){throw 'missing diagnostic reference'}
        foreach($choice in @('允许本次','拒绝')){
            $review=@{jsonrpc='2.0';id=4;method='tools/call';params=@{name='search_everywhere';arguments=@{pattern='main.rs';timeout_ms=25000}}}
            $relay.StandardInput.WriteLine(($review|ConvertTo-Json -Compress -Depth 8))
            $relay.StandardInput.Flush()
            Wait-FlowResult { Get-FlowControls $settings | Where-Object { $_.Current.Name -eq $choice } }
            Invoke-FlowButton $settings $choice
            $answer=$relay.StandardOutput.ReadLineAsync()
            if(!$answer.Wait(4500) -or !$answer.Result){throw 'no review response'}
            $result=($answer.Result|ConvertFrom-Json).result.structuredContent
            if($choice -eq '拒绝' -and $result.code -ne 'REVIEW_DENIED'){throw 'review denial failed'}
            if($choice -eq '允许本次' -and $result.total -ne 1){throw 'single review failed'}
        }
        $history=@{jsonrpc='2.0';id=5;method='tools/call';params=@{name='index_changes';arguments=@{action='renamed'}}}
        $before=Join-Path $root 'Project/src/extra.rs'
        $after=Join-Path $root 'Project/src/renamed.rs'
        [System.IO.File]::WriteAllText($before,'temporary fixture')
        $message.params=@{name='count';arguments=@{folder=(Join-Path $root 'Project');pattern='ext:rs'}}
        Wait-FlowResult { (Invoke-FlowRpc $relay $message).result.structuredContent.count -eq 2 }
        Rename-Item -LiteralPath $before -NewName 'renamed.rs'
        Wait-FlowResult { (Invoke-FlowRpc $relay $history).result.structuredContent.events[0].path -eq $after }
        Remove-Item -LiteralPath $after
        Wait-FlowResult { (Invoke-FlowRpc $relay $message).result.structuredContent.count -eq 1 }
        if((Invoke-FlowRpc $relay $history).result.structuredContent.count -ne 0){throw 'old name exposed after removal'}
        Write-Output 'MCP one-time review, denial, create, rename, delete and history filtering passed'
        Invoke-FlowButton $settings '运行配置诊断'
        Test-FlowTemplatePreview $settings $endpoint $key
        Invoke-FlowButton $settings '返回服务管理'
        Invoke-FlowButton $settings '撤权'
        Invoke-FlowButton $settings '确认'
        if(!$relay.WaitForExit(4500)){throw 'relay left running after revocation'}
        $denied=Invoke-WebRequest -Method Post -Uri $endpoint -ContentType 'application/json' -Headers $headers -Body $data -NoProxy -TimeoutSec 5 -SkipHttpErrorCheck
        if($denied.StatusCode -ne 401){throw 'old client survived revocation'}
        Test-FlowAgentSettings $settings $info $endpoint
        Invoke-FlowButton $settings '常规'
        Invoke-FlowButton $settings '彻底退出 flowGo'
        if(!$app.WaitForExit(4500) -or $app.ExitCode -ne 0){throw 'shutdown failed'}
        $probe=[System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback,$port)
        $probe.Start()
        $probe.Stop()
        Assert-FlowMcpNoPlaintext $key
        $events=Get-ChildItem -LiteralPath "$root/flowGo/logs" -Filter '*.jsonl' -File |
            ForEach-Object {Get-Content -LiteralPath $_.FullName} | ForEach-Object {
                if($_.Contains('main.rs') -or $_.Contains('ext:rs') -or $_.Contains('smoke-')){throw 'raw request in diagnostic log'}
                $_ | ConvertFrom-Json
            }
        $match=@($events | Where-Object { $_.operation -eq $operation -and $_.event -eq 'AccessDenied' -and $_.stage -eq 'Authorize' })
        if($match.Count -ne 1){throw 'diagnostic reference mismatch'}
        Write-Output 'MCP stop, restart, HTTP, stdio, tool scope, revoke, plaintext scan and shutdown passed'
    }finally{
        if(!$relay.HasExited){$relay.Kill()}
        $relay.Dispose()
    }
}
