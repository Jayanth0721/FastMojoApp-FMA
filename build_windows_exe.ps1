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

# 3. Bundle ffmpeg/ffprobe alongside FastMojoApp.exe if installed on PATH
foreach ($tool in @("ffmpeg.exe", "ffprobe.exe")) {
    $cmd = Get-Command $tool -ErrorAction SilentlyContinue
    if ($cmd -and (Test-Path $cmd.Source)) {
        Copy-Item -Force $cmd.Source "dist\FastMojoApp\$tool"
    }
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
