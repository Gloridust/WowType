$ErrorActionPreference = 'Stop'
$testDir = Join-Path $env:RUNNER_TEMP ('wowtype-rollback-' + [guid]::NewGuid().ToString('N'))
$package = Join-Path $testDir 'package'
New-Item -ItemType Directory -Force -Path (Join-Path $package 'data') | Out-Null
try {
    $installer = Join-Path $PSScriptRoot '..\windows\install.ps1'
    $source = Get-Content -Raw -Encoding UTF8 -LiteralPath $installer
    $source = [regex]::Replace($source, '(?s)\$principal = New-Object Security\.Principal\.WindowsPrincipal.*?\r?\n\}', '# Administrator check is outside this isolated test')
    $inject = @'
function Rename-Item {
    param($LiteralPath, $NewName, $ErrorAction)
    if ($env:WOWTYPE_TEST_FAILURE -eq 'rename' -and $NewName -like 'wowtype-settings.exe.backup-*') { throw 'Injected rename failure' }
    Microsoft.PowerShell.Management\Rename-Item @PSBoundParameters
}
function Copy-Item {
    param([switch]$Force, $LiteralPath, $Destination)
    if ($env:WOWTYPE_TEST_FAILURE -eq 'copy' -and $LiteralPath -like '*wowtype-settings.exe') { throw 'Injected copy failure' }
    Microsoft.PowerShell.Management\Copy-Item @PSBoundParameters
}
'@
    $source = $source.Replace("`$ErrorActionPreference = 'Stop'", "`$ErrorActionPreference = 'Stop'`r`n$inject")
    [IO.File]::WriteAllText((Join-Path $package 'install.ps1'), $source, [Text.UTF8Encoding]::new($true))
    Set-Content (Join-Path $package 'wowtype.dll') 'new dll'
    Set-Content (Join-Path $package 'wowtype-settings.exe') 'new settings'
    Set-Content (Join-Path $package 'data\lexicon.tsv') 'words'
    Set-Content (Join-Path $package 'data\english.txt') 'words'
    foreach ($failure in @('rename', 'copy')) {
        $target = Join-Path $testDir $failure
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        Set-Content (Join-Path $target 'wowtype.dll') 'old dll'
        Set-Content (Join-Path $target 'wowtype-settings.exe') 'old settings'
        $env:WOWTYPE_TEST_FAILURE = $failure
        $result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $package 'install.ps1') -Target $target 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0 -or $result -notmatch "Injected $failure failure") { throw "Expected $failure failure, got: $result" }
        if ((Get-Content -Raw (Join-Path $target 'wowtype.dll')).Trim() -ne 'old dll') { throw "DLL was not restored after $failure failure" }
        if ((Get-Content -Raw (Join-Path $target 'wowtype-settings.exe')).Trim() -ne 'old settings') { throw "Settings program was not restored after $failure failure" }
        if (@(Get-ChildItem $target -Filter '*.backup-*').Count -ne 0) { throw "Old files were not restored after $failure failure" }
    }
} finally {
    Remove-Item Env:WOWTYPE_TEST_FAILURE -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $testDir -Recurse -Force -ErrorAction SilentlyContinue
}
