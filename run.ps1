# 启动 opencode-fastip
# 用法:
#   .\run.ps1           # 开发模式 (cargo run)
#   .\run.ps1 -Release  # release 模式

param(
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $root
try {
    $cargoArgs = @('run', '--bin', 'nsh-app-opencode-fastip')
    if ($Release) {
        $cargoArgs += '--release'
    }
    & cargo @cargoArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
