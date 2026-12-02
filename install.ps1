$ErrorActionPreference = 'Stop'

try {
    $version = $env:WOWTYPE_VERSION
    $yes = -not [string]::IsNullOrEmpty($env:WOWTYPE_YES)
    $help = $false
    $uninstall = $false
    $noImConfig = $false
    $noRestart = $false
    for ($i = 0; $i -lt $args.Count; $i++) {
        switch -Regex ($args[$i]) {
            '^--?(help|h|\?)$' { $help = $true; break }
            '^--?(yes|y)$' { $yes = $true; break }
            '^--?uninstall$' { $uninstall = $true; break }
            '^--?no-?im-?config$' { $noImConfig = $true; break }
            '^--?no-?restart$' { $noRestart = $true; break }
            '^--?version$' {
                $i++
                if ($i -ge $args.Count -or $args[$i].StartsWith('-')) { throw 'Version requires a value.' }
                $version = $args[$i]
                break
            }
            default { throw "Unknown argument: $($args[$i])" }
        }
    }
    if ($help) {
        Write-Host 'Usage: install.ps1 [-Version <release>] [-Yes] [-NoImConfig] [-NoRestart] [-Help] [-Uninstall]'
        Write-Host 'Version selects a release (default: latest); Yes accepts defaults. Linux package removal still confirms the full transaction.'
        Write-Host 'Uninstall removes WowType only and keeps user settings, dictionaries, and other input-method configuration.'
        exit 0
    }
    if ($version -and $version -notmatch '^v?[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$') { throw 'Invalid release version.' }
    $repo = if ($env:WOWTYPE_REPO) { $env:WOWTYPE_REPO } else { 'Gloridust/WowType' }
    if ($repo -notmatch '^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$') { throw 'Invalid WOWTYPE_REPO.' }

    $windows = $env:OS -eq 'Windows_NT'
    $temp = Join-Path ([IO.Path]::GetTempPath()) ('wowtype-install-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        if (-not $windows) {
            $script = $env:WOWTYPE_INSTALL_SH
            if (-not $script) {
                $localScript = Join-Path $PSScriptRoot 'install.sh'
                if (Test-Path -LiteralPath $localScript -PathType Leaf) { $script = $localScript }
            }
            if (-not $script) {
                $script = Join-Path $temp 'install.sh'
                Invoke-WebRequest -UseBasicParsing -Uri "https://raw.githubusercontent.com/$repo/main/install.sh" -OutFile $script -TimeoutSec 60
            }
            $oldVersion = $env:WOWTYPE_VERSION
            $oldYes = $env:WOWTYPE_YES
            try {
                if ($version) { $env:WOWTYPE_VERSION = $version }
                if ($yes) { $env:WOWTYPE_YES = '1' }
                $bashArgs = @($script)
                if ($uninstall) { $bashArgs += '--uninstall' }
                if ($version) { $bashArgs += @('--version', $version) }
                if ($yes) { $bashArgs += '--yes' }
                if ($noImConfig) { $bashArgs += '--no-im-config' }
                if ($noRestart) { $bashArgs += '--no-restart' }
                & bash @bashArgs
                if ($LASTEXITCODE -ne 0) { throw "install.sh failed with exit code $LASTEXITCODE." }
            } finally {
                $env:WOWTYPE_VERSION = $oldVersion
                $env:WOWTYPE_YES = $oldYes
            }
        } else {
            if ($noImConfig -or $noRestart) { throw 'NoImConfig and NoRestart apply only to Linux input-method setup.' }
            if ($uninstall) {
                $appId = '{8AF92801-E722-42A0-A358-07EFD5436DF4}_is1'
                $entry = $null
                $uninstallSubKey = "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\$appId"
                $registryViews = if ([Environment]::Is64BitOperatingSystem) {
                    @([Microsoft.Win32.RegistryView]::Registry64, [Microsoft.Win32.RegistryView]::Registry32)
                } else { @([Microsoft.Win32.RegistryView]::Registry32) }
                foreach ($registryView in $registryViews) {
                    $baseKey = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, $registryView)
                    try {
                        $machineKey = $baseKey.OpenSubKey($uninstallSubKey, $false)
                        if ($machineKey) {
                            try {
                                $uninstallString = $machineKey.GetValue('UninstallString', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                                if ($uninstallString) { $entry = [pscustomobject]@{ UninstallString = $uninstallString }; break }
                            } finally { $machineKey.Dispose() }
                        }
                    } finally { $baseKey.Dispose() }
                }
                if (-not $entry -or -not $entry.UninstallString) {
                    throw 'WowType is not registered as installed for this computer.'
                }
                $command = [string]$entry.UninstallString
                if ($command -match '^\s*"([^"]+)"') {
                    $uninstaller = $Matches[1]
                } elseif ($command -match '^\s*(\S+)') {
                    $uninstaller = $Matches[1]
                } else {
                    throw 'The WowType uninstall command is invalid.'
                }
                if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf)) {
                    throw "The WowType uninstaller is missing: $uninstaller"
                }
                if ($yes) {
                    $process = Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Wait -PassThru
                } else {
                    $process = Start-Process -FilePath $uninstaller -Wait -PassThru
                }
                if ($process.ExitCode -ne 0) { throw "WowType uninstaller failed with exit code $($process.ExitCode)." }
                foreach ($registryView in $registryViews) {
                    $baseKey = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, $registryView)
                    try {
                        $remainingKey = $baseKey.OpenSubKey($uninstallSubKey, $false)
                        if ($remainingKey) {
                            $remainingKey.Dispose()
                            throw 'WowType uninstall was cancelled or did not complete.'
                        }
                    } finally { $baseKey.Dispose() }
                }
                Write-Host 'WowType was uninstalled. User settings and dictionaries were kept.'
                return
            }
            if (-not [Environment]::Is64BitOperatingSystem -or $env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') {
                throw 'The released Windows installer supports x64 only.'
            }
            $latest = -not $version
            if ($latest) {
                $request = [Net.HttpWebRequest]::Create("https://github.com/$repo/releases/latest")
                $request.Timeout = 60000
                $request.UserAgent = 'WowType-installer'
                $response = $request.GetResponse()
                try {
                    $path = $response.ResponseUri.AbsolutePath
                    if ($path -notmatch '/releases/tag/([^/]+)$') { throw 'Could not determine the latest release.' }
                    $version = $Matches[1]
                } finally { $response.Close() }
            }
            if ($version -notmatch '^[vV]?[a-zA-Z0-9][a-zA-Z0-9._+~^-]*$') { throw 'Invalid release version.' }
            $sums = Join-Path $temp 'SHA256SUMS'
            if ($latest) {
                $tagCandidates = @($version)
            } elseif ($version -match '^[vV](.+)$') {
                $number = $Matches[1]
                $tagCandidates = @($version)
                if ($version -cne "v$number") { $tagCandidates += "v$number" }
            } else {
                $number = $version
                $tagCandidates = @($version, "v$version")
            }
            $tag = $null
            $base = $null
            foreach ($candidateTag in $tagCandidates) {
                if (-not $latest) {
                    $encodedTag = [Uri]::EscapeDataString($candidateTag)
                    # The tag page also exists for tags without a GitHub Release.
                    # expanded_assets is only available for an actual release, so
                    # a tag-only candidate can fall through to its v-prefixed form.
                    $releaseRequest = [Net.HttpWebRequest]::Create("https://github.com/$repo/releases/expanded_assets/$encodedTag")
                    $releaseRequest.Timeout = 60000
                    $releaseRequest.UserAgent = 'WowType-installer'
                    try {
                        $releaseResponse = $releaseRequest.GetResponse()
                        $releaseResponse.Close()
                    } catch [Net.WebException] {
                        $statusCode = 0
                        if ($_.Exception.Response) {
                            $statusCode = [int]$_.Exception.Response.StatusCode
                            $_.Exception.Response.Close()
                        }
                        if ($statusCode -eq 404) { continue }
                        throw
                    }
                }
                $candidateBase = "https://github.com/$repo/releases/download/$candidateTag"
                $tag = $candidateTag
                $base = $candidateBase
                break
            }
            if (-not $base) { throw "No published release tag matched '$version'." }
            Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums -TimeoutSec 60 -ErrorAction Stop
            $number = $tag -replace '^[vV]', ''
            $package = "WowType-$number-windows-x64-setup.exe"
            $setup = Join-Path $temp $package
            $pattern = '^([a-fA-F0-9]{64})\s+\*?' + [regex]::Escape($package) + '$'
            $matches = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match $pattern })
            if ($matches.Count -ne 1) { throw "Missing or duplicate checksum for $package." }
            $expected = ([regex]::Match($matches[0], $pattern)).Groups[1].Value
            $oldProgress = $ProgressPreference
            try {
                $ProgressPreference = 'SilentlyContinue'
                Invoke-WebRequest -UseBasicParsing -Uri "$base/$package" -OutFile $setup -TimeoutSec 600
            } finally { $ProgressPreference = $oldProgress }
            if ((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash -ne $expected) { throw "Checksum mismatch for $package." }
            $options = @('/NORESTART')
            if ($yes) { $options += @('/VERYSILENT', '/SUPPRESSMSGBOXES') }
            $process = Start-Process -FilePath $setup -ArgumentList $options -Wait -PassThru
            if ($process.ExitCode -eq 100) {
                $programFiles = if ($env:ProgramW6432) { $env:ProgramW6432 } else { $env:ProgramFiles }
                $settingsPath = Join-Path $programFiles 'WowType\wowtype-settings.exe'
                $retryCommand = '& "' + $settingsPath + '" --enable-input'
                throw ("Setup installed the files, but could not register the input method. In the intended user session, run {0} without elevation to retry registration." -f $retryCommand)
            }
            if ($process.ExitCode -ne 0) { throw "Installer failed with exit code $($process.ExitCode)." }
            Write-Host 'Setup completed. Verify WowType in the intended user session; older installers may not report registration failures.'
        }
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
