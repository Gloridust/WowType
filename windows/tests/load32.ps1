# 在 32 位的 Windows PowerShell 里建一个 WowType 的文本服务对象（不激活），看载入的是不是 32 位的 wowtype32.dll：
# 32 位的应用走的就是这条路（32 位的注册表视图里的 COM 类 → wowtype32.dll）。CI 的 Windows 任务装好以后跑：
#
#   & "$env:SystemRoot\SysWOW64\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File windows\tests\load32.ps1
#
# -Hold <文件>：建好以后写这个文件，接着一直开着（这个进程锁着 wowtype32.dll，看升级时能不能把它改名换下来）。
# 退出码：0 好了，1 建不了，2 不是 32 位的进程，3 载入的不是 wowtype32.dll。
param([string]$Hold)

$ErrorActionPreference = 'Stop'
if ([IntPtr]::Size -ne 4) {
    Write-Host '不是 32 位的进程'
    exit 2
}
$service = [Activator]::CreateInstance([type]::GetTypeFromCLSID([guid]'A895B83F-8F60-4990-A48F-17821E3BC14A'))
if ($null -eq $service) {
    exit 1
}
$module = (Get-Process -Id $PID).Modules | Where-Object { $_.ModuleName -eq 'wowtype32.dll' }
if (-not $module) {
    Write-Host '载入的不是 wowtype32.dll'
    exit 3
}
Write-Host "32 位的进程载入了 $($module.FileName)"
if ($Hold) {
    New-Item -ItemType File -Force -Path $Hold | Out-Null
    Start-Sleep -Seconds 900
}
exit 0
