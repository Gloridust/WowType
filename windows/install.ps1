<#
WowType 的 Windows 安装 / 卸载脚本（第一阶段，没有图形安装程序）。

  安装：右键「以管理员身份运行 PowerShell」，在解开的 WowType-<版本>-windows-x64 目录里：
        powershell -ExecutionPolicy Bypass -File .\install.ps1
  卸载：powershell -ExecutionPolicy Bypass -File .\install.ps1 -Uninstall

装到 %ProgramFiles%\WowType（商店应用、开始菜单的搜索框只能载入这种位置的输入法），用 regsvr32 注册，
注册时就默认启用；装好以后用 Win + 空格切到 WowType。正在使用的 DLL 和设置程序会先改名留着，
下次安装时清理已退出的旧文件；新文件正常安装。用户数据（%LOCALAPPDATA%\WowType）不动。
#>
param(
    [switch]$Uninstall,
    # 装到哪（测试用）；默认 %ProgramFiles%\WowType
    [string]$Target = (Join-Path $env:ProgramFiles 'WowType')
)

$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw '要用管理员身份运行（注册输入法要写 HKEY_LOCAL_MACHINE）'
}

function Invoke-Regsvr32([string[]]$arguments) {
    $p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList $arguments -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "regsvr32 $($arguments -join ' ') 失败：$($p.ExitCode)" }
}

function Invoke-InputListChange([string]$settings, [string]$argument) {
    $p = Start-Process -FilePath $settings -ArgumentList $argument -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "输入法列表操作 $argument 失败：$($p.ExitCode)" }
}

$dll = Join-Path $Target 'wowtype.dll'
$startMenuLink = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\WowType 设置.lnk'

if ($Uninstall) {
    $settings = Join-Path $Target 'wowtype-settings.exe'
    $inputListError = $null
    if (Test-Path $settings) {
        try { Invoke-InputListChange $settings '--disable-input' } catch { $inputListError = $_ }
    }
    if (Test-Path $dll) {
        Invoke-Regsvr32 @('/u', '/s', "`"$dll`"")
    }
    Remove-Item -Force $startMenuLink -ErrorAction SilentlyContinue
    # 正在用着的 DLL 删不掉：留给重启以后
    Get-ChildItem -Path $Target -ErrorAction SilentlyContinue | ForEach-Object {
        if ($inputListError -and $_.Name -in @('wowtype-settings.exe', 'install.ps1')) { return }
        try { Remove-Item -Recurse -Force $_.FullName } catch { Write-Warning "$($_.Exception.Message)（重启以后再删）" }
    }
    if (-not $inputListError) { try { Remove-Item -Force $Target } catch {} }
    if ($inputListError) { throw "卸载输入法列表失败，重试所需文件保留在 $Target：$inputListError" }
    Write-Host '卸载完成。用户数据保留在' (Join-Path $env:LOCALAPPDATA 'WowType')
    return
}

foreach ($f in @('wowtype.dll', 'wowtype-settings.exe', 'data\lexicon.tsv', 'data\english.txt')) {
    if (-not (Test-Path -LiteralPath (Join-Path $source $f) -PathType Leaf)) { throw "安装包里没有 $f" }
}

# 冲突目录不能作为文件覆盖，先检查后再移动任何旧程序。
foreach ($file in @('wowtype.dll', 'wowtype-settings.exe', 'data\lexicon.tsv', 'data\english.txt')) {
    $installed = Join-Path $Target $file
    if (Test-Path -LiteralPath $installed -PathType Container) {
        throw "安装位置已有同名目录：$installed。请先处理该目录后重试"
    }
}
$dataPath = Join-Path $Target 'data'
if ((Test-Path -LiteralPath $dataPath) -and -not (Test-Path -LiteralPath $dataPath -PathType Container)) {
    throw "安装位置的数据目录被文件占用：$dataPath。请先处理该文件后重试"
}
New-Item -ItemType Directory -Force -Path $dataPath | Out-Null
# 运行中的 DLL 和设置程序不能覆盖，但可以改名；下次安装时清理已退出的旧文件。
$binaries = @('wowtype.dll', 'wowtype-settings.exe')
foreach ($binary in $binaries) {
    Get-ChildItem -Path $Target -Filter "$binary.old-*" -ErrorAction SilentlyContinue | ForEach-Object {
        try { Remove-Item -Force $_.FullName } catch {}
    }
}
$renamed = @{}
$copyAttempted = @()
try {
    foreach ($binary in $binaries) {
        $installed = Join-Path $Target $binary
        if (Test-Path -LiteralPath $installed -PathType Leaf) {
            $oldName = "$binary.backup-" + [guid]::NewGuid().ToString('N')
            Rename-Item -LiteralPath $installed -NewName $oldName
            $renamed[$binary] = Join-Path $Target $oldName
        }
    }
    foreach ($binary in $binaries) {
        $copyAttempted += $binary
        Copy-Item -Force -LiteralPath (Join-Path $source $binary) -Destination (Join-Path $Target $binary)
    }
} catch {
    $installError = $_
    foreach ($binary in $copyAttempted) {
        $installed = Join-Path $Target $binary
        try { Remove-Item -Force -LiteralPath $installed -ErrorAction Stop } catch {
            if (Test-Path -LiteralPath $installed) { Write-Warning "无法清理未完成的安装文件 $installed：$($_.Exception.Message)" }
        }
    }
    foreach ($binary in $binaries) {
        if ($renamed.ContainsKey($binary)) {
            try { Rename-Item -LiteralPath $renamed[$binary] -NewName $binary -ErrorAction Stop } catch {
                Write-Warning "无法恢复 $binary，旧文件保留在 $($renamed[$binary])：$($_.Exception.Message)"
            }
        }
    }
    throw $installError
}
# 只有安装成功的旧文件才能在下次安装时清理；恢复失败的备份保留供用户处理。
foreach ($binary in $binaries) {
    if ($renamed.ContainsKey($binary)) {
        $oldName = "$binary.old-" + [guid]::NewGuid().ToString('N')
        try { Rename-Item -LiteralPath $renamed[$binary] -NewName $oldName -ErrorAction Stop } catch {
            Write-Warning "旧文件保留在 $($renamed[$binary])：$($_.Exception.Message)"
        }
    }
}
Copy-Item -Force -Recurse (Join-Path $source 'data\*') (Join-Path $Target 'data')
foreach ($f in @('install.ps1', 'LICENSE', 'README.txt')) {
    if (Test-Path (Join-Path $source $f)) { Copy-Item -Force (Join-Path $source $f) $Target }
}

Invoke-Regsvr32 @('/s', "`"$dll`"")
# 加进当前用户的键盘列表（和安装程序一样）
$settings = Join-Path $Target 'wowtype-settings.exe'
Invoke-InputListChange $settings '--enable-input'
# 开始菜单里放一个「WowType 设置」
$settings = Join-Path $Target 'wowtype-settings.exe'
if (Test-Path $settings) {
    # 放不上快捷方式（精简过的系统没有开始菜单目录）不算装失败
    try {
        $folder = Split-Path $startMenuLink
        New-Item -ItemType Directory -Force -Path $folder | Out-Null
        # WScript.Shell 存不了中文名字的快捷方式：先用英文名存，再改名
        $ascii = Join-Path $folder 'WowType-settings.lnk'
        $shell = New-Object -ComObject WScript.Shell
        $link = $shell.CreateShortcut($ascii)
        $link.TargetPath = $settings
        $link.Save()
        Move-Item -Force -LiteralPath $ascii -Destination $startMenuLink
    } catch {
        Write-Warning "开始菜单的快捷方式没放上：$($_.Exception.Message)。设置窗口在 $settings"
    }
}
Write-Host "安装完成：$Target"
Write-Host '在「设置 → 时间和语言 → 语言和区域」的中文（简体）键盘里能看到 WowType，用 Win + 空格切过去。'
Write-Host '设置：开始菜单里的「WowType 设置」，或者任务栏上「中」按钮右键。卸载：.\install.ps1 -Uninstall'
