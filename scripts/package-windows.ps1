param(
    [string]$Version = "",
    [string]$Arch = "x64",
    [string]$Bin = "",
    [string]$DistDir = "",
    [string]$DefaultWorkspace = "@bundle/example",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

if (-not $Version) {
    if ($env:VERSION) { $Version = $env:VERSION } else { $Version = "0.0.1" }
}
if (-not $DistDir) { $DistDir = Join-Path $Root "dist" }
if (-not $Bin) { $Bin = Join-Path $Root "target\release\deveco-rune.exe" }

if (-not $SkipBuild) {
    Write-Host "building release binary: cargo build --release -p deveco-rune"
    Push-Location $Root
    try {
        & cargo build --release -p deveco-rune --locked --offline
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    }
    finally {
        Pop-Location
    }
}

if (-not (Test-Path -LiteralPath $Bin -PathType Leaf)) {
    throw "release binary not found: $Bin (run cargo build --release -p deveco-rune or unset -SkipBuild)"
}

$RuntimePlatform = "win32-$Arch"
$AgentRuntime = Join-Path $Root "integrations\deveco-code\runtime\$RuntimePlatform"
$AgentExecutable = Join-Path $AgentRuntime "bin\deveco.exe"
if (-not (Test-Path -LiteralPath $AgentExecutable -PathType Leaf)) {
    throw "built-in deveco-code runtime not found: $AgentRuntime (run scripts/build-deveco-code.sh in Git Bash on Windows)"
}

$AppName = "DevEco Code Desktop"
$AppDir = Join-Path $DistDir $AppName
$Resources = Join-Path $AppDir "resources"
$Zip = Join-Path $DistDir "DevEco-Code-Desktop-$Version-windows-$Arch.zip"

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
if (Test-Path -LiteralPath $AppDir) { Remove-Item -LiteralPath $AppDir -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Resources | Out-Null

Copy-Item -LiteralPath $Bin -Destination (Join-Path $AppDir "deveco-code-desktop.exe") -Force
Write-Host "bundling deveco-code runtime: $AgentRuntime"
Copy-Item -LiteralPath $AgentRuntime -Destination (Join-Path $Resources "agent") -Recurse -Force

if ($DefaultWorkspace -eq "@bundle/example") {
    Copy-Item -LiteralPath (Join-Path $Root "examples\generic-workspace") `
        -Destination (Join-Path $Resources "example-workspace") -Recurse -Force
    $homegraph = Join-Path $Resources "example-workspace\.homegraph"
    if (Test-Path -LiteralPath $homegraph) { Remove-Item -LiteralPath $homegraph -Recurse -Force }
    Get-ChildItem -LiteralPath (Join-Path $Resources "example-workspace") -Recurse -Force `
        -Filter ".DS_Store" -ErrorAction SilentlyContinue | Remove-Item -Force
}
else {
    New-Item -ItemType Directory -Force -Path (Join-Path $Resources "example-workspace") | Out-Null
}

$icon = Join-Path $Root "packaging\AppIcon.ico"
if (Test-Path -LiteralPath $icon) {
    Copy-Item -LiteralPath $icon -Destination (Join-Path $AppDir "AppIcon.ico") -Force
}

$BuildStamp = Get-Date -Format "yyyy-MM-dd HH:mm"
Set-Content -LiteralPath (Join-Path $Resources "build-info.txt") -Value $BuildStamp -Encoding Ascii
Write-Host "build stamp: $BuildStamp"

$Readme = @"
DevEco Code Desktop $Version (Windows $Arch)

运行：
  双击 deveco-code-desktop.exe

默认会打开随应用分发的示例工作区（首次运行复制到
%APPDATA%\DevEco Code Desktop\workspaces\example-workspace）。
也可以指定工作区：
  deveco-code-desktop.exe --workspace C:\path\to\project
或设置环境变量 DEVECO_RUNE_WORKSPACE。

内置 deveco-code AI 运行时位于 resources\agent\。
当前发布包未做代码签名，首次运行若出现 SmartScreen 提示，
点击“更多信息”后选择“仍要运行”即可。
"@
[System.IO.File]::WriteAllText(
    (Join-Path $Resources "README.txt"),
    $Readme,
    (New-Object System.Text.UTF8Encoding($false))
)

if (Test-Path -LiteralPath $Zip) { Remove-Item -LiteralPath $Zip -Force }
Compress-Archive -LiteralPath $AppDir -DestinationPath $Zip -CompressionLevel Optimal -Force

$hash = (Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash.ToLowerInvariant()
$checkSumLine = "$hash  $(Split-Path -Leaf $Zip)"
Set-Content -LiteralPath (Join-Path $DistDir "SHA256SUMS.txt") -Value $checkSumLine -Encoding Ascii

Write-Host "Created:"
Write-Host "  $AppDir"
Write-Host "  $Zip"
