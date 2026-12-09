#Requires -RunAsAdministrator
<#
.SYNOPSIS
    注册 opencode-fastip 的提权计划任务（只需一次 UAC）。

.DESCRIPTION
    把 apply-hosts.exe 复制到一个稳定位置，并注册一个 RunLevel=Highest 的计划任务。
    之后主进程用普通权限 `schtasks /Run` 触发它，不再需要 UAC。

    为什么要计划任务而不是让应用自己提权：
      托盘应用整体提权会导致每次开机弹 UAC；而写 hosts 又必须要管理员。
      计划任务在注册时提权一次，之后按需以最高权限执行。

.PARAMETER Uninstall
    删除计划任务与安装的 helper。

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File bootstrap-task.ps1
#>
param(
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$TaskName = 'opencode-fastip\ApplyHosts'
$DataDir = Join-Path $env:LOCALAPPDATA 'opencode-fastip'
$BinDir = Join-Path $DataDir 'bin'
$Helper = Join-Path $BinDir 'apply-hosts.exe'
$Pending = Join-Path $DataDir 'pending.json'
$Result = Join-Path $DataDir 'result.json'

function Write-Step($msg) { Write-Host "  $msg" }
function Write-Ok($msg) { Write-Host "  [OK] $msg" -ForegroundColor Green }
function Write-Warn2($msg) { Write-Host "  [!] $msg" -ForegroundColor Yellow }

Write-Host "opencode-fastip · 计划任务" -ForegroundColor Cyan
Write-Host ""

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host "需要管理员权限。请右键以管理员身份运行，或：" -ForegroundColor Red
    Write-Host "  Start-Process powershell -Verb RunAs -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','$PSCommandPath'"
    exit 1
}

# ---------- 卸载 ----------
if ($Uninstall) {
    Write-Step "删除计划任务 $TaskName ..."
    schtasks /Delete /TN $TaskName /F 2>$null | Out-Null
    if ($LASTEXITCODE -eq 0) { Write-Ok "已删除" } else { Write-Warn2 "任务不存在或删除失败" }

    if (Test-Path $Helper) {
        Remove-Item $Helper -Force
        Write-Ok "已删除 $Helper"
    }
    exit 0
}

# ---------- 1. 找 helper ----------
Write-Step "定位 apply-hosts.exe ..."
$candidates = @(
    (Join-Path $PSScriptRoot '..\target\release\apply-hosts.exe'),
    (Join-Path $PSScriptRoot '..\target\debug\apply-hosts.exe'),
    (Join-Path $PSScriptRoot 'apply-hosts.exe')
) | ForEach-Object { [System.IO.Path]::GetFullPath($_) }

$source = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $source) {
    Write-Host "找不到 apply-hosts.exe。先构建：" -ForegroundColor Red
    Write-Host "  cargo build --release --bin apply-hosts"
    exit 1
}
Write-Ok "源: $source"

# ---------- 2. 复制到稳定位置 ----------
Write-Step "安装到 $BinDir ..."
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
# helper 正在运行时不能覆盖：先改名再删
if (Test-Path $Helper) {
    try {
        Copy-Item $source $Helper -Force
    } catch {
        $old = "$Helper.old"
        Move-Item $Helper $old -Force -ErrorAction SilentlyContinue
        Copy-Item $source $Helper -Force
        Remove-Item $old -Force -ErrorAction SilentlyContinue
    }
} else {
    Copy-Item $source $Helper -Force
}
if (-not (Test-Path $Helper)) { Write-Host "复制失败" -ForegroundColor Red; exit 1 }
$ver = (Get-Item $Helper).Length
Write-Ok ("已安装 ({0:N0} KB)" -f ($ver / 1KB))

# ---------- 3. 注册计划任务 ----------
Write-Step "注册计划任务 $TaskName ..."

# 先删旧的，保证动作与路径是最新的
schtasks /Delete /TN $TaskName /F 2>$null | Out-Null

# 用 XML 定义，才能精确控制 RunLevel 与「无触发器」
$xml = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>opencode-fastip elevated hosts writer (pending.json to hosts)</Description>
    <URI>\$TaskName</URI>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>$env:USERDOMAIN\$env:USERNAME</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT5M</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>$Helper</Command>
      <Arguments>"$Pending" --result "$Result"</Arguments>
    </Exec>
  </Actions>
</Task>
"@

$tmpXml = Join-Path $env:TEMP "opencode-fastip-task-$PID.xml"
# schtasks 需要 Unicode(UTF-16 LE with BOM)
[System.IO.File]::WriteAllText($tmpXml, $xml, [System.Text.Encoding]::Unicode)
$createOut = schtasks /Create /TN $TaskName /XML $tmpXml /F 2>&1
$created = $LASTEXITCODE -eq 0
Remove-Item $tmpXml -Force -ErrorAction SilentlyContinue

if (-not $created) {
    Write-Host "注册失败：" -ForegroundColor Red
    $createOut | ForEach-Object { Write-Host "  $_" }
    exit 1
}
Write-Ok "已注册（RunLevel = HighestAvailable，无触发器，按需运行）"

# ---------- 4. 验证 ----------
Write-Step "验证任务属性 ..."
$info = schtasks /Query /TN $TaskName /V /FO LIST 2>$null | Out-String
if ($info -match 'Highest') { Write-Ok "运行级别: 最高" } else { Write-Warn2 "未确认运行级别" }
if ($info -match 'Ready|就绪') { Write-Ok "状态: 就绪" } else { Write-Warn2 "状态未知" }

Write-Host ""
Write-Host "完成。触发方式（普通权限即可）：" -ForegroundColor Cyan
Write-Host "  schtasks /Run /TN `"$TaskName`""
Write-Host ""
Write-Host "手工验证 helper 本身（不写 hosts）：" -ForegroundColor Cyan
Write-Host "  & `"$Helper`" `"$Pending`" --result `"$Result`" --dry-run"
