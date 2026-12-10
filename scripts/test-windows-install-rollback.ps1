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
    if ($env:WOWTYPE_TEST_FAILURE -eq 'restore' -and $NewName -eq 'wowtype-settings.exe') { throw 'Injected restore failure' }
    Microsoft.PowerShell.Management\Rename-Item @PSBoundParameters
}
function Copy-Item {
    param([switch]$Force, $LiteralPath, $Destination)
    if ($env:WOWTYPE_TEST_FAILURE -in @('copy', 'restore') -and $LiteralPath -like '*wowtype-settings.exe') { throw 'Injected copy failure' }
    if ($env:WOWTYPE_TEST_FAILURE -eq 'preview-copy' -and $LiteralPath -like '*wowtype-settings-ui.exe') { throw 'Injected preview-copy failure' }
    if ($env:WOWTYPE_TEST_FAILURE -eq 'data-copy' -and $LiteralPath -like '*\data\lexicon.tsv') { throw 'Injected data-copy failure' }
    Microsoft.PowerShell.Management\Copy-Item @PSBoundParameters
}
'@
    $source = $source.Replace("`$ErrorActionPreference = 'Stop'", "`$ErrorActionPreference = 'Stop'`r`n$inject")
    [IO.File]::WriteAllText((Join-Path $package 'install.ps1'), $source, [Text.UTF8Encoding]::new($true))
    Set-Content (Join-Path $package 'wowtype.dll') 'new dll'
    Set-Content (Join-Path $package 'wowtype-settings.exe') 'new settings'
    Set-Content (Join-Path $package 'wowtype-settings-ui.exe') 'new preview'
    Set-Content (Join-Path $package 'data\lexicon.tsv') 'words'
    Set-Content (Join-Path $package 'data\english.txt') 'words'
    foreach ($conflict in @('wowtype.dll', 'wowtype-settings.exe', 'wowtype-settings-ui.exe', 'data', 'data\lexicon.tsv', 'data\english.txt')) {
        $target = Join-Path $testDir ("conflict-" + $conflict.Replace('\', '-'))
        New-Item -ItemType Directory -Force -Path $target | Out-Null
        if ($conflict -eq 'data') {
            Set-Content -LiteralPath (Join-Path $target 'data') 'keep data file'
        } else {
            New-Item -ItemType Directory -Force -Path (Join-Path $target $conflict) | Out-Null
            Set-Content -LiteralPath (Join-Path $target "$conflict\keep.txt") 'keep directory contents'
        }
        $other = if ($conflict -eq 'wowtype.dll') { 'wowtype-settings.exe' } else { 'wowtype.dll' }
        Set-Content -LiteralPath (Join-Path $target $other) 'old binary'
        $result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $package 'install.ps1') -Target $target 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0 -or $result -notmatch '安装位置') { throw "Expected target conflict, got: $result" }
        if ((Get-Content -Raw -LiteralPath (Join-Path $target $other)).Trim() -ne 'old binary') { throw "Existing binary changed for $conflict" }
        $kept = if ($conflict -eq 'data') { Join-Path $target 'data' } else { Join-Path $target "$conflict\keep.txt" }
        $expected = if ($conflict -eq 'data') { 'keep data file' } else { 'keep directory contents' }
        if (-not (Test-Path -LiteralPath $kept -PathType Leaf) -or (Get-Content -Raw -LiteralPath $kept).Trim() -ne $expected) { throw "Conflict content changed for $conflict" }
        if (@(Get-ChildItem $target -Filter '*.backup-*').Count -ne 0) { throw "Old binary moved for $conflict" }
    }
    foreach ($failure in @('rename', 'copy', 'preview-copy', 'data-copy')) {
        $target = Join-Path $testDir $failure
        $dataDir = Join-Path $target 'data'
        New-Item -ItemType Directory -Force -Path $dataDir | Out-Null
        Set-Content (Join-Path $target 'wowtype.dll') 'old dll'
        Set-Content (Join-Path $target 'wowtype-settings.exe') 'old settings'
        Set-Content (Join-Path $target 'wowtype-settings-ui.exe') 'old preview'
        Set-Content -LiteralPath (Join-Path $dataDir 'lexicon.tsv') 'old lexicon'
        Set-Content -LiteralPath (Join-Path $dataDir 'english.txt') 'old English'
        Set-Content -LiteralPath (Join-Path $dataDir 'unrelated.tsv') 'unrelated data'
        $env:WOWTYPE_TEST_FAILURE = $failure
        $result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $package 'install.ps1') -Target $target 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0 -or $result -notmatch "Injected $failure failure") { throw "Expected $failure failure, got: $result" }
        if ((Get-Content -Raw (Join-Path $target 'wowtype.dll')).Trim() -ne 'old dll') { throw "DLL was not restored after $failure failure" }
        if ((Get-Content -Raw (Join-Path $target 'wowtype-settings.exe')).Trim() -ne 'old settings') { throw "Settings program was not restored after $failure failure" }
        if ((Get-Content -Raw (Join-Path $target 'wowtype-settings-ui.exe')).Trim() -ne 'old preview') { throw "Preview was not restored after $failure failure" }
        if ((Get-Content -LiteralPath (Join-Path $dataDir 'lexicon.tsv')) -ne 'old lexicon' -or
            (Get-Content -LiteralPath (Join-Path $dataDir 'english.txt')) -ne 'old English' -or
            (Get-Content -LiteralPath (Join-Path $dataDir 'unrelated.tsv')) -ne 'unrelated data') { throw "Dictionary files changed after $failure failure" }
        if (@(Get-ChildItem -LiteralPath $target -Filter '*.backup-*' -Recurse).Count -ne 0) { throw "Old files were not restored after $failure failure" }
    }
    $target = Join-Path $testDir 'restore'
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    Set-Content (Join-Path $target 'wowtype.dll') 'old dll'
    Set-Content (Join-Path $target 'wowtype-settings.exe') 'old settings'
    $env:WOWTYPE_TEST_FAILURE = 'restore'
    $result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $package 'install.ps1') -Target $target 2>&1 | Out-String -Width 4096
    $backups = @(Get-ChildItem $target -Filter 'wowtype-settings.exe.backup-*')
    if ($LASTEXITCODE -eq 0 -or $result -notmatch 'Injected copy failure' -or $backups.Count -ne 1) { throw "Expected preserved backup, got: $result" }
    $normalizedOutput = $result -replace '\s', ''
    $normalizedPath = $backups[0].FullName -replace '\s', ''
    if ((Get-Content -Raw $backups[0].FullName).Trim() -ne 'old settings' -or -not $normalizedOutput.Contains($normalizedPath)) { throw 'Backup content or reported path is incorrect' }
    $env:WOWTYPE_TEST_FAILURE = 'copy'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $package 'install.ps1') -Target $target 2>&1 | Out-Null
    if (-not (Test-Path -LiteralPath $backups[0].FullName)) { throw 'A later install removed the recovery backup' }
} finally {
    Remove-Item Env:WOWTYPE_TEST_FAILURE -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $testDir -Recurse -Force -ErrorAction SilentlyContinue
}
