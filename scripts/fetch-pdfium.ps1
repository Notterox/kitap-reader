# Downloads the prebuilt PDFium library (https://github.com/bblanchon/pdfium-binaries)
# into vendor/pdfium. build.rs copies pdfium.dll next to the built executable.
param(
    [string]$Release = "latest",
    [string]$Arch = "x64"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $root "vendor\pdfium"
New-Item -ItemType Directory -Force $dest | Out-Null

if ($Release -eq "latest") {
    $url = "https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-win-$Arch.tgz"
} else {
    $url = "https://github.com/bblanchon/pdfium-binaries/releases/download/$Release/pdfium-win-$Arch.tgz"
}
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("pdfium-" + [guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
    $archive = Join-Path $tmp "pdfium.tgz"
    Write-Host "Downloading $url"
    Invoke-WebRequest -Uri $url -OutFile $archive -UseBasicParsing
    tar -xzf $archive -C $tmp
    Copy-Item (Join-Path $tmp "bin\pdfium.dll") $dest -Force
    if (Test-Path (Join-Path $tmp "VERSION")) { Copy-Item (Join-Path $tmp "VERSION") $dest -Force }
    if (Test-Path (Join-Path $tmp "LICENSE")) { Copy-Item (Join-Path $tmp "LICENSE") $dest -Force }
    Write-Host "pdfium.dll installed to $dest"
} finally {
    Remove-Item -Recurse -Force $tmp
}
