<#
.SYNOPSIS
    使用 cargo-ndk 为 Android 构建 libwowtype_android_jni.so 并输出到 mobile/android/app/src/main/jniLibs。

.EXAMPLE
    .\scripts\build-android-jni.ps1
    .\scripts\build-android-jni.ps1 -Abis @("arm64-v8a") -Profile debug
#>
param(
    [string[]]$Abis = @("arm64-v8a", "armeabi-v7a", "x86_64"),
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [int]$Platform = 26
)

$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$ManifestPath = Join-Path $RepoRoot "bindings\android-jni\Cargo.toml"
$OutDir = Join-Path $RepoRoot "mobile\android\app\src\main\jniLibs"

if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) {
    Write-Error "未找到 cargo-ndk。请先执行: cargo install cargo-ndk"
}

$argsList = @("ndk", "--platform", $Platform.ToString(), "-o", $OutDir)
foreach ($abi in $Abis) {
    $argsList += @("-t", $abi)
}
$argsList += @("build", "--manifest-path", $ManifestPath)
if ($Profile -eq "release") {
    $argsList += "--release"
}

Write-Host "Running: cargo $($argsList -join ' ')"
& cargo @argsList
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

# libwowtype_android_jni.so 已静态链接 wowtype-core 的 rlib，移除冗余的 libwowtype_core.so 减小 APK 体积
Get-ChildItem -Path $OutDir -Recurse -Filter "libwowtype_core.so" -ErrorAction SilentlyContinue |
    Remove-Item -Force

Write-Host "JNI libraries generated under: $OutDir"
