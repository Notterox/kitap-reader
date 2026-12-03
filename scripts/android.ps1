# Kitap Reader for Android: build, run on the emulator, screenshot, logs.
# Usage: powershell -File scripts\android.ps1 <command> [arg]
#   emu [avd]      Boot an emulator: medium_phone (default) or medium_tablet; no-op if one runs
#   build [all]    Rust library (x86_64 for the emulator; `all` adds arm64 for phones) + debug APK
#   release        Release APK for phones (arm64 only) to dist\, signed with the debug key
#   install        Install the debug APK on the emulator
#   run            build + install + launch
#   launch         Restart the app
#   push <file>    Copy a book into the app's Books folder (Open a book lists it)
#   shot [name]    Screenshot to target\android-shots\<name>.png (default: timestamp)
#   log            This app's recent logcat lines
#   crash          The crash buffer
#   stop           Shut the emulator down
param([Parameter(Position = 0)][string]$Cmd = 'help', [Parameter(Position = 1)][string]$Arg)

$ErrorActionPreference = 'Stop'
$Root = Split-Path $PSScriptRoot -Parent
$Gradle = Join-Path $Root 'android'
$Pkg = 'io.github.notterox.kitap'
$Activity = "$Pkg/.KitapActivity"
$NdkVersion = '29.0.14206865'

$env:ANDROID_HOME = 'C:\Home\Soft\Scoop\apps\android-cli\current\Sdk'
$env:ANDROID_NDK_HOME = Join-Path $env:ANDROID_HOME "ndk\$NdkVersion"
$env:ANDROID_USER_HOME = 'C:\Home\Soft\Scoop\apps\android-cli\current\userhome'   # holds the debug keystore
$env:ANDROID_AVD_HOME = Join-Path $env:ANDROID_USER_HOME 'avd'                    # emulator ignores ANDROID_USER_HOME
$env:JAVA_HOME = 'C:\Home\Soft\Scoop\apps\temurin21-jdk\current'
$adb = Join-Path $env:ANDROID_HOME 'platform-tools\adb.exe'
$apk = Join-Path $Gradle 'app\build\outputs\apk\debug\app-debug.apk'
$Books = "/sdcard/Android/data/$Pkg/files/Books"

function Test-Booted { $ErrorActionPreference = 'Continue'; ((& $adb shell getprop sys.boot_completed 2>&1) -join '') -match '^1' }

function Start-Emu([string]$avd) {
    if (-not $avd) { $avd = 'medium_phone' }
    if (Test-Booted) { 'Emulator already running.'; return }
    # `android emulator start` stays attached to the emulator when run from a
    # script, so start it as its own process and wait for the boot over adb.
    Start-Process -FilePath 'android' -ArgumentList '--no-metrics', 'emulator', 'start', $avd -WindowStyle Hidden | Out-Null
    for ($i = 0; $i -lt 120 -and -not (Test-Booted); $i++) { Start-Sleep 2 }
    if (Test-Booted) { 'Emulator booted.' } else { throw "Emulator did not boot; see $env:ANDROID_USER_HOME\$avd\emulator.log" }
}

function Invoke-Build([string]$which, [string]$task = 'assembleDebug') {
    $targets = switch ($which) {
        'all'   { @('-t', 'x86_64', '-t', 'arm64-v8a') }
        'phone' { @('-t', 'arm64-v8a') }
        default { @('-t', 'x86_64') }
    }
    # Start empty, so the APK holds only the ABIs built now.
    $jni = Join-Path $Gradle 'app\src\main\jniLibs'
    if (Test-Path $jni) { Remove-Item $jni -Recurse -Force }
    Push-Location $Root
    try {
        # The crate is a desktop binary plus a library; Android loads the library as a cdylib.
        & cargo ndk @targets --platform 26 -o $jni rustc --lib --release --crate-type cdylib
        if ($LASTEXITCODE) { throw "Rust build failed ($LASTEXITCODE)" }
        # cargo-ndk also copies dependencies' own dylibs (djvu-rs builds one); the app needs only its own.
        Get-ChildItem $jni -Recurse -File -Filter *.so | Where-Object Name -ne 'libkitap_reader.so' | Remove-Item
    } finally { Pop-Location }
    Push-Location $Gradle
    try { & .\gradlew.bat ":app:$task" -q; if ($LASTEXITCODE) { throw "Gradle build failed ($LASTEXITCODE)" } }
    finally { Pop-Location }
    if ($task -eq 'assembleDebug') { "Built $apk" }
}

function Invoke-Release {
    # Phones are arm64; x86_64 (emulators) would double the APK.
    Invoke-Build 'phone' 'assembleRelease'
    $version = (Select-String -Path (Join-Path $Gradle 'app\build.gradle') -Pattern "versionName = '(.+)'").Matches[0].Groups[1].Value
    $dist = Join-Path $Root 'dist'; New-Item -ItemType Directory -Force $dist | Out-Null
    $out = Join-Path $dist "kitap-reader-$version-android.apk"
    Copy-Item (Join-Path $Gradle 'app\build\outputs\apk\release\app-release.apk') $out -Force
    "Built $out ($([math]::Round((Get-Item $out).Length / 1MB, 1)) MB)"
}

function Install-Apk {
    $ErrorActionPreference = 'Continue'   # adb writes failures to stderr; inspect them instead of throwing
    $out = (& $adb install -r $apk 2>&1) -join "`n"
    if ($out -match 'INSTALL_FAILED_UPDATE_INCOMPATIBLE') {
        'Signature mismatch with the installed app: uninstalling it first.'
        & $adb uninstall $Pkg | Out-Null
        $out = (& $adb install -r $apk 2>&1) -join "`n"
    }
    $out
    if ($out -notmatch 'Success') { throw 'Install failed.' }
}

function Invoke-Launch { & $adb shell am start -W -n $Activity | Select-String 'Status|TotalTime' }

function Get-Shot([string]$name) {
    if (-not $name) { $name = Get-Date -Format 'yyyyMMdd-HHmmss' }
    $dir = Join-Path $Root 'target\android-shots'; New-Item -ItemType Directory -Force $dir | Out-Null
    $out = Join-Path $dir "$name.png"
    & $adb shell screencap -p /sdcard/__shot.png
    & $adb pull /sdcard/__shot.png $out | Out-Null
    & $adb shell rm /sdcard/__shot.png
    $out
}

switch ($Cmd) {
    'emu'     { Start-Emu $Arg }
    'build'   { Invoke-Build $Arg }
    'release' { Invoke-Release }
    'install' { Install-Apk }
    'run'     { Start-Emu; Invoke-Build $Arg; Install-Apk | Out-Null; & $adb logcat -c; Invoke-Launch }
    'launch'  { & $adb shell am force-stop $Pkg; & $adb logcat -c; Invoke-Launch }
    'push' {
        # The app creates its Books folder at start; one made by adb belongs to
        # the shell user and the app cannot read it. So start the app first.
        if (((& $adb shell "[ -d $Books ] && echo yes") -join '') -ne 'yes') { Invoke-Launch | Out-Null; Start-Sleep 2 }
        & $adb push $Arg "$Books/"
    }
    'shot'    { Get-Shot $Arg }
    'log'     { $p = (& $adb shell pidof $Pkg); if ($p) { & $adb logcat -d --pid=$p | Select-Object -Last 80 } else { 'App not running.'; & $adb logcat -d -s kitap:* RustStdoutStderr:* AndroidRuntime:* | Select-Object -Last 40 } }
    'crash'   { & $adb logcat -d -b crash }
    'stop'    { & $adb emu kill }
    default   { Get-Content $PSCommandPath | Select-Object -Skip 1 -First 13 | ForEach-Object { $_ -replace '^# ?', '' } }
}
