$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$url      = if ($env:NSH_DOWNLOAD_URL) { $env:NSH_DOWNLOAD_URL } else { 'https://ghfast.top/https://github.com/longbridge/nsh/releases/download/v0.9.0/nsh-windows-x86_64.zip' }
$expected = '2fded0e8d9634a81e4d9cabba297a7e1a17786664f318eb19851c873e856a8c4'
$total    = 136124880
$chunks   = 16
$work     = Join-Path $env:TEMP 'nsh-dl'
$zip      = Join-Path $work 'nsh-windows-x86_64.zip'
$size     = [math]::Ceiling($total / $chunks)

function Get-ChunkRange([int]$i) {
    $s = ($i - 1) * $size
    $e = [math]::Min($s + $size - 1, $total - 1)
    return @($s, ($e - $s + 1))
}

# 找出需要补的段
$need = @()
for ($i = 1; $i -le $chunks; $i++) {
    $p = Join-Path $work ("part{0:D2}.bin" -f $i)
    $r = Get-ChunkRange $i
    $want = $r[1]
    $have = if (Test-Path $p) { (Get-Item $p).Length } else { 0 }
    if ($have -ne $want) { $need += $i }
}
Write-Host ("需要补下载的段: " + ($need -join ', '))
if ($need.Count -eq 0) { Write-Host '全部就绪，跳过下载' }

$sw = [System.Diagnostics.Stopwatch]::StartNew()
foreach ($i in $need) {
    $r = Get-ChunkRange $i
    $s = $r[0]; $len = $r[1]; $e = $s + $len - 1
    $out = Join-Path $work ("part{0:D2}.bin" -f $i)
    $ok = $false
    for ($try = 1; $try -le 6 -and -not $ok; $try++) {
        $before = (Get-Item $out -ErrorAction SilentlyContinue).Length
        Write-Host ("  part{0:D2} 第{1}次  {2:N1} MB ..." -f $i, $try, ($len / 1MB))
        & curl.exe -sS -L --max-time 900 -r "$s-$e" -o $out $url 2>$null
        $have = if (Test-Path $out) { (Get-Item $out).Length } else { 0 }
        if ($have -eq $len) { $ok = $true; Write-Host ("  part{0:D2} OK ({1:N0}s 累计)" -f $i, $sw.Elapsed.TotalSeconds) }
        else {
            $body = if ($have -lt 1000 -and $have -gt 0) { (Get-Content $out -Raw) } else { '' }
            $code = if ($body -match '(\d{3})') { $Matches[1] } else { "len=$have" }
            Write-Host ("  part{0:D2} 失败 ({1})，退避重试" -f $i, $code)
            Start-Sleep -Seconds ([math]::Min(20, 4 * $try))
        }
    }
    if (-not $ok) { throw "part$i 多次重试仍失败" }
}
$sw.Stop()
Write-Host ("补下载完成，用时 {0:N1}s" -f $sw.Elapsed.TotalSeconds)

# 拼接
Write-Host '拼接...'
$fs = [System.IO.File]::Create($zip)
try {
    for ($i = 1; $i -le $chunks; $i++) {
        $p = Join-Path $work ("part{0:D2}.bin" -f $i)
        $bytes = [System.IO.File]::ReadAllBytes($p)
        $fs.Write($bytes, 0, $bytes.Length)
    }
} finally { $fs.Dispose() }

$len = (Get-Item $zip).Length
Write-Host ("拼接结果 {0:N0} 字节 (期望 {1:N0})" -f $len, $total)
if ($len -ne $total) { throw '大小不符' }

Write-Host '校验 SHA-256...'
$actual = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLower()
if ($actual -ne $expected) { throw "SHA256 不匹配`n  期望 $expected`n  实际 $actual" }
Write-Host "SHA-256 OK"

# 安装
$dir = Join-Path $env:LOCALAPPDATA 'nsh'
$ex = Join-Path $work 'x'
Write-Host '解压...'
Expand-Archive -Path $zip -DestinationPath $ex -Force
$src = Join-Path $ex 'nsh'
if (-not (Test-Path (Join-Path $src 'bin\nsh.exe'))) { throw '压缩包里没有 nsh\bin\nsh.exe' }

$kept = 'nshms', 'builds', 'source'
if (Test-Path $dir) {
    Get-ChildItem -Force $dir | Where-Object { $kept -notcontains $_.Name } | Remove-Item -Recurse -Force
    Get-ChildItem -Force $src | Move-Item -Destination $dir
} else {
    Move-Item -Path $src -Destination $dir
}
Write-Host "已安装到 $dir"

$bin = Join-Path $dir 'bin'
Write-Host ("版本: " + (& (Join-Path $bin 'nsh.exe') --version))

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
$entries = if ($userPath) { $userPath -split ';' | Where-Object { $_ } } else { @() }
if ($entries -notcontains $bin) {
    [Environment]::SetEnvironmentVariable('Path', (@($entries) + $bin) -join ';', 'User')
    Write-Host "已把 $bin 加入用户 PATH（新终端生效）"
} else {
    Write-Host "PATH 已包含 $bin"
}

Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
Write-Host '完成'
