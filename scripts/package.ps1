# 构建 helper + 打包，并把 helper / 注册脚本放进安装目录。
#
# 安装器改为管理员安装（Program Files）：helper 与 app 都在用户不可写的位置，
# 安装完成后由 elevated 安装器直接注册计划任务，不再让用户手工运行可被替换的脚本。
#
# 用法：
#   .\scripts\package.ps1
#   # 需要 nsh 和 Inno Setup 6（ISCC.exe）；没有 ISCC 时只生成 .iss。

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host '=== 1. 构建 apply-hosts ===' -ForegroundColor Cyan
& cargo build --release --bin apply-hosts
if ($LASTEXITCODE -ne 0) { throw 'cargo build --release --bin apply-hosts 失败' }

Write-Host '=== 2. nsh package ===' -ForegroundColor Cyan
& nsh package --target windows --icon assets/icon.png
if ($LASTEXITCODE -ne 0) { throw 'nsh package 失败' }

$appOut = Join-Path $root '.nsh\out\opencode-fastip'
$scriptsOut = Join-Path $appOut 'scripts'
if (-not (Test-Path $appOut)) { throw "找不到打包产物: $appOut" }
New-Item -ItemType Directory -Path $scriptsOut -Force | Out-Null

Write-Host '=== 3. 复制 helper / bootstrap ===' -ForegroundColor Cyan
Copy-Item (Join-Path $root 'target\release\apply-hosts.exe') (Join-Path $scriptsOut 'apply-hosts.exe') -Force
Copy-Item (Join-Path $PSScriptRoot 'bootstrap-task.ps1') (Join-Path $scriptsOut 'bootstrap-task.ps1') -Force

# 让便携 zip 也包含 helper / bootstrap。
$zip = Join-Path $root '.nsh\out\opencode-fastip.zip'
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $appOut '*') -DestinationPath $zip -Force

Write-Host '=== 4. 调整 Inno 安装脚本 ===' -ForegroundColor Cyan
$iss = Join-Path $root '.nsh\out\opencode-fastip.iss'
if (-not (Test-Path $iss)) { throw "找不到 Inno 脚本: $iss" }

$text = Get-Content $iss -Raw
# app 与 helper 都装进 Program Files；安装器 elevated。
$text = $text -replace 'PrivilegesRequired=lowest', 'PrivilegesRequired=admin'
# 和 `nsh package` 的产物路径保持一致：.nsh/out/opencode-fastip-setup.exe
if ($text -match '(?m)^OutputDir=') {
    $text = $text -replace '(?m)^OutputDir=.*$', 'OutputDir=.'
} else {
    $text = $text -replace '(?m)^\[Setup\]\r?\n', "[Setup]`r`nOutputDir=.`r`n"
}
# 安装完成后直接注册任务；安装器已经是管理员，不再额外弹 UAC。
$bootstrapRun = 'Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\scripts\bootstrap-task.ps1"""; StatusMsg: "Registering hosts task..."; Flags: waituntilterminated 64bit'
if ($text -notmatch 'bootstrap-task\.ps1') {
    $text = $text -replace '(?m)^\[Run\]\r?\n', "[Run]`r`n$bootstrapRun`r`n"
}
# 装完后启动主程序时丢掉管理员令牌，别让托盘应用以 admin 运行。
$text = $text -replace 'Flags: nowait postinstall skipifsilent', 'Flags: nowait postinstall skipifsilent runasoriginaluser'
# 卸载时删掉计划任务与 helper。注意：必须插在 [Code] 之前，
# 追加到文件末尾会被当成 Pascal 代码。
$uninstallRun = 'Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""opencode-fastip\ApplyHosts"" /F"; Flags: runhidden waituntilterminated 64bit; RunOnceId: "RemoveFastipTask"'
$extraSections = ''
if ($text -notmatch '\[UninstallRun\]') {
    $extraSections += "[UninstallRun]`r`n$uninstallRun`r`n`r`n"
}
# helper 是 bootstrap 复制到 {app} 的，不在 [Files] 清单里，卸载时显式删掉。
if ($text -notmatch '\[UninstallDelete\]') {
    $extraSections += "[UninstallDelete]`r`nType: files; Name: ""{app}\apply-hosts.exe""`r`nType: files; Name: ""{commonpf}\opencode-fastip\apply-hosts.exe""`r`n`r`n"
}
if ($extraSections) {
    if ($text -match '(?m)^\[Code\]') {
        $text = $text -replace '(?m)^\[Code\]', ($extraSections + '[Code]')
    } else {
        $text += "`r`n$extraSections"
    }
}
# 关键替换必须真的生效，静默失败的代价太高：装错权限级别、
# 应用以管理员身份常驻、或计划任务没注册。
if ($text -notmatch 'PrivilegesRequired=admin') {
    throw '未能把 PrivilegesRequired 改为 admin（.iss 格式可能变了）'
}
if ($text -notmatch 'bootstrap-task\.ps1') {
    throw '未能在安装脚本中注入 bootstrap-task.ps1 注册步骤'
}
if ($text -match 'nowait postinstall skipifsilent(?! runasoriginaluser)') {
    throw '未能给安装后启动加 runasoriginaluser（应用可能以管理员身份运行）'
}
if ($text -notmatch '(?m)^OutputDir=\.\s*$') {
    throw '未能把 OutputDir 改到 .\（产物路径会错位）'
}

[System.IO.File]::WriteAllText($iss, $text, (New-Object System.Text.UTF8Encoding($false)))

$iscc = Get-Command ISCC.exe -ErrorAction SilentlyContinue
if (-not $iscc) {
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
    ) | Where-Object { $_ -and (Test-Path $_) }
    if ($candidates) {
        $iscc = Get-Command ($candidates | Select-Object -First 1) -ErrorAction SilentlyContinue
    }
}
if ($iscc) {
    Write-Host '=== 5. 编译安装包 ===' -ForegroundColor Cyan
    & $iscc.Source $iss
    if ($LASTEXITCODE -ne 0) { throw 'ISCC 编译失败' }
    Remove-Item (Join-Path $root '.nsh\out\Output') -Recurse -Force -ErrorAction SilentlyContinue
    $setup = Join-Path $root '.nsh\out\opencode-fastip-setup.exe'
    Get-FileHash $setup -Algorithm SHA256 | Format-List
} else {
    Write-Host '未找到 ISCC.exe；.iss 已生成，安装 Inno Setup 6 后手动编译：' -ForegroundColor Yellow
    Write-Host "  ISCC.exe `"$iss`""
}

$sums = @(
    (Join-Path $root '.nsh\out\opencode-fastip-setup.exe'),
    (Join-Path $root '.nsh\out\opencode-fastip.zip')
) | Where-Object { Test-Path $_ } | ForEach-Object {
    $hash = (Get-FileHash $_ -Algorithm SHA256).Hash.ToLower()
    "$hash  $(Split-Path $_ -Leaf)"
}
if ($sums) {
    $sums | Set-Content (Join-Path $root '.nsh\out\SHA256SUMS.txt') -Encoding ascii
    Write-Host 'SHA256SUMS.txt written'
}
