# Build a standalone zero-terminal Windows desktop bundle in dist\FastMojoApp\FastMojoApp.exe
$ErrorActionPreference = "Stop"

$py = ".venv\Scripts\python.exe"
if (-not (Test-Path $py)) {
    throw "Virtual environment not found at $py. Run 'uv sync' first."
}

# 1. Generate multi-resolution FastMojoApp.ico from FastMojoApp logo.jpeg
& $py -c "from PIL import Image; img = Image.open('FastMojoApp logo.jpeg').convert('RGBA'); img.save('FastMojoApp.ico', format='ICO', sizes=[(256,256),(128,128),(64,64),(48,48),(32,32),(16,16)])"

# 2. Build standalone --onedir --noconsole Windows app
& $py -m PyInstaller `
    --noconfirm `
    --clean `
    --onedir `
    --noconsole `
    --name FastMojoApp `
    --icon FastMojoApp.ico `
    --add-data "frontend\dist\public;frontend\dist\public" `
    --add-data "backend\services\_win_ocr.ps1;backend\services" `
    --hidden-import uvicorn.logging `
    --hidden-import uvicorn.loops.auto `
    --hidden-import uvicorn.protocols.http.auto `
    --hidden-import uvicorn.protocols.websockets.auto `
    --hidden-import uvicorn.lifespan.on `
    --hidden-import fitz `
    --hidden-import pymupdf `
    --collect-submodules backend `
    desktop.py

# 3. Bundle REAL ffmpeg/ffprobe (>5 MB; never copy 20 KB Chocolatey shim stubs!) alongside FastMojoApp.exe
function Resolve-RealFfmpegTool($toolName) {
    $candidates = @()
    foreach ($libRoot in @("$env:ChocolateyInstall\lib\ffmpeg", "C:\ProgramData\chocolatey\lib\ffmpeg")) {
        if ($libRoot -and (Test-Path $libRoot)) {
            $candidates += Get-ChildItem -Path $libRoot -Recurse -Filter $toolName -File -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
        }
    }
    $cmds = Get-Command $toolName -All -ErrorAction SilentlyContinue
    foreach ($c in $cmds) {
        if ($c.Source -and (Test-Path $c.Source)) {
            $candidates += $c.Source
        }
    }
    foreach ($path in ($candidates | Select-Object -Unique)) {
        if ((Test-Path $path) -and ((Get-Item $path).Length -gt 5MB)) {
            return $path
        }
    }
    return $null
}

foreach ($tool in @("ffmpeg.exe", "ffprobe.exe")) {
    $realPath = Resolve-RealFfmpegTool $tool
    if (-not $realPath) {
        throw "Real non-shim $tool (>5 MB) not found! Refusing to bundle a Chocolatey shim stub."
    }
    Copy-Item -Force $realPath "dist\FastMojoApp\$tool"
    Write-Host ("Bundled real {0} ({1:N1} MB): {2}" -f $tool, ((Get-Item "dist\FastMojoApp\$tool").Length / 1MB), $realPath)
}

# 4. Bundle license, logo asset, and third-party notices alongside FastMojoApp.exe
foreach ($doc in @("LICENSE", "THIRD_PARTY_NOTICES.md", "FastMojoApp logo.jpeg")) {
    if (Test-Path $doc) {
        Copy-Item -Force $doc "dist\FastMojoApp\$doc"
    }
}
if (Test-Path "frontend\assets\logo.jpeg") {
    New-Item -ItemType Directory -Force -Path "dist\FastMojoApp\frontend\dist\public\assets" | Out-Null
    Copy-Item -Force "frontend\assets\logo.jpeg" "dist\FastMojoApp\frontend\dist\public\assets\logo.jpeg"
}

Write-Host "Standalone Windows app built at: dist\FastMojoApp\FastMojoApp.exe"
