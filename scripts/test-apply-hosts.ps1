$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location (Split-Path -Parent $PSScriptRoot)

function Write-Utf8NoBom($Path, $Text) {
    [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

Write-Output '=== 构建 ==='
& cargo build --bin apply-hosts 2>&1 | Select-Object -Last 4 | Out-String

$work = Join-Path $env:TEMP 'apply-hosts-test'
if (Test-Path $work) { Remove-Item $work -Recurse -Force }
New-Item -ItemType Directory -Path $work | Out-Null

# 造一个"像真 hosts"的输入：含其它记录 + 一条别处的旧 pin + 旧注释
$fake = Join-Path $work 'hosts'
$fakeText = @'
# Copyright (c) 1993-2009 Microsoft Corp.

127.0.0.1 kubernetes.docker.internal
# opencode.ai -> 104.25.240.112 (added by pi)
172.64.153.71 opencode.ai
10.0.0.5 internal.corp.example
'@
Write-Utf8NoBom $fake $fakeText

$pending = Join-Path $work 'pending.json'
$result  = Join-Path $work 'result.json'
$pendingText = @'
{
  "request_id": "test-1",
  "entries": [
    { "ip": "104.18.32.1", "domain": "opencode.ai" },
    { "ip": "104.18.32.1", "domain": "www.opencode.ai" },
    { "ip": "104.18.32.1", "domain": "api.opencode.ai" }
  ]
}
'@
Write-Utf8NoBom $pending $pendingText

$helper = Join-Path $PWD 'target\debug\apply-hosts.exe'
function Invoke-Helper([string[]]$HelperArgs) {
    # helper 是 windows 子系统，`&` 不会等它；Start-Process -Wait 才会。
    $p = Start-Process -FilePath $helper -ArgumentList $HelperArgs -Wait -PassThru -NoNewWindow
    return $p.ExitCode
}

Write-Output '=== ① dry-run ==='
$code = Invoke-Helper @("`"$pending`"", '--result', "`"$result`"", '--work-dir', "`"$work`"", '--hosts', "`"$fake`"", '--dry-run')
Write-Output "exit=$code"
Get-Content $result -Raw -Encoding UTF8

Write-Output ''
Write-Output '=== ② 真写（--hosts 指向测试文件，--no-flush）==='
$code = Invoke-Helper @("`"$pending`"", '--result', "`"$result`"", '--work-dir', "`"$work`"", '--hosts', "`"$fake`"", '--no-flush')
Write-Output "exit=$code"
Get-Content $result -Raw -Encoding UTF8

Write-Output ''
Write-Output '=== ③ 结果 hosts 内容 ==='
Get-Content $fake -Encoding UTF8

Write-Output ''
Write-Output '=== ④ 幂等：再跑一次应 unchanged ==='
$code = Invoke-Helper @("`"$pending`"", '--result', "`"$result`"", '--work-dir', "`"$work`"", '--hosts', "`"$fake`"", '--no-flush')
Write-Output "exit=$code"
(Get-Content $result -Raw -Encoding UTF8 | ConvertFrom-Json).action

Write-Output ''
Write-Output '=== ⑤ 固定策略拦截（evil.example）==='
$bad = Join-Path $work 'pending-bad.json'
$badResult = Join-Path $work 'result-bad.json'
$badText = @'
{
  "request_id": "test-bad",
  "entries": [{ "ip": "1.2.3.4", "domain": "evil.example" }]
}
'@
Write-Utf8NoBom $bad $badText
$code = Invoke-Helper @("`"$bad`"", '--result', "`"$badResult`"", '--work-dir', "`"$work`"", '--hosts', "`"$fake`"", '--no-flush')
Write-Output "exit=$code"
Get-Content $badResult -Raw -Encoding UTF8

Write-Output ''
Write-Output '=== ⑥ 备份文件 ==='
Get-ChildItem $work -Filter 'hosts.bak.*' | Select-Object Name,Length | Format-Table -AutoSize
