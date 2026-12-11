#Requires -RunAsAdministrator
<#
.SYNOPSIS
    注册 opencode-fastip 的提权计划任务（只需一次 UAC）。

.DESCRIPTION
    把 apply-hosts.exe 复制到 Program Files 下（只有管理员能替换），并注册一个
    RunLevel=Highest 的计划任务。之后主进程用普通权限 `schtasks /Run` 触发它，
    不再需要 UAC。备份/锁目录固定在 ProgramData，由任务参数传入。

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

$System32 = Join-Path $env:SystemRoot 'System32'
$Schtasks = Join-Path $System32 'schtasks.exe'
$Icacls = Join-Path $System32 'icacls.exe'
$TaskName = 'opencode-fastip\ApplyHosts'
$StateDir = Join-Path $env:LOCALAPPDATA 'opencode-fastip'
$InstallDir = Join-Path $env:ProgramFiles 'opencode-fastip'
$WorkDir = Join-Path $env:ProgramData 'opencode-fastip'
$Helper = Join-Path $InstallDir 'apply-hosts.exe'
$Pending = Join-Path $StateDir 'pending.json'
$Result = Join-Path $WorkDir 'result.json'
$CurrentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

function Write-Step($msg) { Write-Host "  $msg" }
function Write-Ok($msg) { Write-Host "  [OK] $msg" -ForegroundColor Green }
function Write-Warn2($msg) { Write-Host "  [!] $msg" -ForegroundColor Yellow }

# 管理员-only 目录：Users 只能读/执行，不能替换 helper 或备份。
function Set-AdminOnlyDir($Path) {
    New-Item -ItemType Directory -Path $Path -Force | Out-Null
    $item = Get-Item $Path -Force
    if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
        throw "拒绝使用重解析点目录: $Path"
    }
    & $Icacls $Path /reset | Out-Null
    & $Icacls $Path /inheritance:r /grant:r `
        '*S-1-5-32-544:(OI)(CI)F' `
        '*S-1-5-18:(OI)(CI)F' `
        '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "设置目录 ACL 失败: $Path"
    }
}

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
    & $Schtasks /Delete /TN $TaskName /F 2>$null | Out-Null
    if ($LASTEXITCODE -eq 0) { Write-Ok "已删除" } else { Write-Warn2 "任务不存在或删除失败" }

    if (Test-Path $Helper) {
        Remove-Item $Helper -Force
        Write-Ok "已删除 $Helper"
    }
    if ((Test-Path $InstallDir) -and -not (Get-ChildItem $InstallDir -Force | Select-Object -First 1)) {
        Remove-Item $InstallDir -Force
        Write-Ok "已删除空目录 $InstallDir"
    }
    Write-Warn2 "备份/日志保留在 $WorkDir 和 $StateDir，如需彻底清理请手动删除"
    exit 0
}

# ---------- 1. 找 helper ----------
Write-Step "定位 apply-hosts.exe ..."
$candidates = @(
    (Join-Path $PSScriptRoot 'apply-hosts.exe'),
    (Join-Path $PSScriptRoot '..\target\release\apply-hosts.exe'),
    (Join-Path $PSScriptRoot '..\target\debug\apply-hosts.exe')
) | ForEach-Object { [System.IO.Path]::GetFullPath($_) }

# 取最新构建的 helper：开发机上 release 往往比 debug 旧，固定按目录顺序挑会把旧 exe 装回去。
$source = $candidates | Where-Object { Test-Path $_ } |
    Sort-Object { (Get-Item $_).LastWriteTimeUtc } -Descending | Select-Object -First 1
if (-not $source) {
    Write-Host "找不到 apply-hosts.exe。先构建：" -ForegroundColor Red
    Write-Host "  cargo build --release --bin apply-hosts"
    exit 1
}
Write-Ok "源: $source"

# ---------- 2. 复制到管理员-only 位置 ----------
Write-Step "安装到 $InstallDir ..."
Set-AdminOnlyDir $InstallDir
Set-AdminOnlyDir $WorkDir
if ([System.IO.Path]::GetFullPath($source) -eq [System.IO.Path]::GetFullPath($Helper)) {
    Write-Ok "helper 已在安装位置"
} elseif (Test-Path $Helper) {
    # helper 正在运行时不能覆盖：先改名再删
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
Write-Ok "helper/备份目录已限制为管理员可写"

# 旧版 helper 在用户可写目录；新版任务注册成功后清掉，避免遗留可替换的副本。
$LegacyBin = Join-Path $StateDir 'bin'
if (Test-Path $LegacyBin) {
    Remove-Item $LegacyBin -Recurse -Force -ErrorAction SilentlyContinue
    if (-not (Test-Path $LegacyBin)) { Write-Ok "已清理旧 helper: $LegacyBin" }
    else { Write-Warn2 "旧 helper 仍在使用，稍后可手动删除: $LegacyBin" }
}

# ---------- 3. 注册计划任务 ----------
Write-Step "注册计划任务 $TaskName ..."

# 先删旧的，保证动作与路径是最新的
& $Schtasks /Delete /TN $TaskName /F 2>$null | Out-Null

# 路径里可能带 & 等 XML 特殊字符，先转义再拼 XML。
function XmlEscape($s) { [System.Security.SecurityElement]::Escape($s) }
$XmlHelper = XmlEscape $Helper
$XmlPending = XmlEscape $Pending
$XmlResult = XmlEscape $Result
$XmlWorkDir = XmlEscape $WorkDir

# 用 XML 定义，才能精确控制 RunLevel 与「无触发器」
$xml = @"
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>opencode-fastip elevated hosts writer (fixed opencode.ai policy)</Description>
    <URI>\$TaskName</URI>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>$CurrentSid</UserId>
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
      <Command>$XmlHelper</Command>
      <Arguments>"$XmlPending" --result "$XmlResult" --work-dir "$XmlWorkDir"</Arguments>
    </Exec>
  </Actions>
</Task>
"@

$tmpXml = Join-Path $env:TEMP "opencode-fastip-task-$PID.xml"
# schtasks 需要 Unicode(UTF-16 LE with BOM)
[System.IO.File]::WriteAllText($tmpXml, $xml, [System.Text.Encoding]::Unicode)
$createOut = & $Schtasks /Create /TN $TaskName /XML $tmpXml /F 2>&1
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
# 运行级别和参数只在 /XML 里出现；/V /FO LIST 看不到，别误报 [!]。
$xmlInfo = & $Schtasks /Query /TN $TaskName /XML 2>$null | Out-String
$stateInfo = & $Schtasks /Query /TN $TaskName /V /FO LIST 2>$null | Out-String
if ($xmlInfo -match 'HighestAvailable') { Write-Ok "运行级别: 最高" } else { Write-Warn2 "未确认运行级别" }
if ($xmlInfo -match '--work-dir') { Write-Ok "固定工作目录: $WorkDir" } else { Write-Warn2 "未确认 --work-dir 参数" }
if ($stateInfo -match 'Ready|就绪') { Write-Ok "状态: 就绪" } else { Write-Warn2 "状态未知" }

Write-Host ""
Write-Host "完成。helper: $Helper" -ForegroundColor Cyan
Write-Host "触发方式（普通权限即可）：" -ForegroundColor Cyan
Write-Host "  schtasks /Run /TN `"$TaskName`""
Write-Host ""
Write-Host "手工验证 helper 本身（不写 hosts）：" -ForegroundColor Cyan
Write-Host "  & `"$Helper`" `"$Pending`" --result `"$StateDir\result-dry.json`" --dry-run"
