$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location D:\Coding\opencode-fastip

Write-Output '=== 构建 ==='
& cargo build --bin apply-hosts 2>&1 | Select-Object -Last 4 | Out-String

$work = Join-Path $env:TEMP 'apply-hosts-test'
if (Test-Path $work) { Remove-Item $work -Recurse -Force }
New-Item -ItemType Directory -Path $work | Out-Null

# 造一个"像真 hosts"的输入：含其它记录 + 一条别处的旧 pin + 旧注释
$fake = Join-Path $work 'hosts'
@'
# Copyright (c) 1993-2009 Microsoft Corp.

127.0.0.1 kubernetes.docker.internal
# opencode.ai -> 104.25.240.112 (added by pi)
172.64.153.71 opencode.ai
10.0.0.5 internal.corp.example
'@ | Set-Content -Path $fake -Encoding utf8NoBOM

$pending = Join-Path $work 'pending.json'
$result  = Join-Path $work 'result.json'
@'
{
  "request_id": "test-1",
  "entries": [
    { "ip": "104.18.32.1", "domain": "opencode.ai" },
    { "ip": "104.18.32.1", "domain": "www.opencode.ai" },
    { "ip": "104.18.32.1", "domain": "api.opencode.ai" }
  ],
  "allowed_domains": ["opencode.ai", "www.opencode.ai", "api.opencode.ai"],
  "backup_dir": null
}
'@ | Set-Content -Path $pending -Encoding utf8NoBOM

Write-Output '=== ① dry-run ==='
& .\target\debug\apply-hosts.exe $pending --result $result --hosts $fake --dry-run
Write-Output "exit=$LASTEXITCODE"
Get-Content $result

Write-Output ''
Write-Output '=== ② 真写（--hosts 指向测试文件，--no-flush）==='
& .\target\debug\apply-hosts.exe $pending --result $result --hosts $fake --no-flush
Write-Output "exit=$LASTEXITCODE"
Get-Content $result

Write-Output ''
Write-Output '=== ③ 结果 hosts 内容 ==='
Get-Content $fake

Write-Output ''
Write-Output '=== ④ 幂等：再跑一次应 unchanged ==='
& .\target\debug\apply-hosts.exe $pending --result $result --hosts $fake --no-flush
Write-Output "exit=$LASTEXITCODE"
(Get-Content $result -Raw | ConvertFrom-Json).action

Write-Output ''
Write-Output '=== ⑤ 白名单拦截 ==='
$bad = Join-Path $work 'pending-bad.json'
@'
{
  "request_id": "test-bad",
  "entries": [{ "ip": "1.2.3.4", "domain": "evil.example" }],
  "allowed_domains": ["opencode.ai"]
}
'@ | Set-Content -Path $bad -Encoding utf8NoBOM
& .\target\debug\apply-hosts.exe $bad --result (Join-Path $work 'result-bad.json') --hosts $fake --no-flush
Write-Output "exit=$LASTEXITCODE"
Get-Content (Join-Path $work 'result-bad.json')

Write-Output ''
Write-Output '=== ⑥ 备份文件 ==='
Get-ChildItem $work -Filter 'hosts.bak.*' | Select-Object Name,Length | Format-Table -AutoSize
