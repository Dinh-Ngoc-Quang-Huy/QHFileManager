# QHFileManager: phat hanh mot phien ban moi len GitHub Releases, de cac may dang dung tu cap nhat.
#
#   .\tools\phat-hanh.ps1 -Version 1.0.0 -Notes "Them goi tieng Viet"
#   .\tools\phat-hanh.ps1 -Version 1.0.1 -NotesFile ghi-chu.md -NoUpload   # chi build va ky, khong dang
#
# Lam gi:
#   1. Build ban release voi phien ban -Version, kenh stable, kiem tra cap nhat tu repo ben duoi.
#   2. Tao bo cai (Inno Setup) QHFileManager-<ver>-setup.exe va file exe le QHFileManager-<ver>.exe.
#   3. Ky tung file bang khoa rieng (%USERPROFILE%\.qhfilemanager\update-signing.key, hoac ban sao
#      ngoai repo tai ..\.qhfilemanager\update-signing.key): app chi cai ban cap nhat co chu ky dung
#      khoa nay (crates/app/src/update_sig.rs).
#   4. Dang len GitHub Releases bang `gh` (can `gh auth login` truoc). Khong co gh thi in huong dan
#      tai len bang tay.
#
# Phien ban moi phai LON HON ban dang chay tren may nguoi dung (1.0.0 -> 1.0.1 -> 1.1.0 ...).
# Mat khoa rieng = cac may da cai se khong nhan ban cap nhat nao nua: hay sao luu file khoa.

param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$Notes = "",
    [string]$NotesFile = "",
    [switch]$NoUpload
)

$ErrorActionPreference = "Stop"
$repoName = "Dinh-Ngoc-Quang-Huy/QHFileManager"
$root = Split-Path -Parent $PSScriptRoot
$keyCandidates = @(
    (Join-Path $env:USERPROFILE ".qhfilemanager\update-signing.key"),
    (Join-Path (Split-Path -Parent $root) ".qhfilemanager\update-signing.key")
)
$keyFile = $keyCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
$prefix = "QHFileManager-"

if ($Version -notmatch '^\d+\.\d+\.\d+(-(rc\.\d+|nightly\.\d{8}))?$') {
    throw "Phien ban '$Version' khong hop le: dung dang 1.2.3 (hoac 1.2.3-rc.1)."
}
if (-not $keyFile) {
    throw "Khong thay khoa ky o $($keyCandidates -join ' hoac '). Tao bang: cargo xtask keygen `"$($keyCandidates[0])`" (roi dua khoa cong khai vao update_sig.rs)."
}
Write-Host "== Dung khoa ky: $keyFile" -ForegroundColor DarkCyan

$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location $root

# 1. Build
Write-Host "== Build QHFileManager $Version (release)" -ForegroundColor Cyan
$env:ARKE_VERSION = $Version
$env:ARKE_CHANNEL = if ($Version -match '-rc\.') { "rc" } elseif ($Version -match '-nightly\.') { "nightly" } else { "stable" }
$env:ARKE_RELEASES_REPO = $repoName
cargo build --release --bin QHFileManager
if ($LASTEXITCODE -ne 0) { throw "Build loi." }

$out = Join-Path $root "dist-qh\$Version"
New-Item -ItemType Directory -Force $out | Out-Null
$exeAsset = "$prefix$Version.exe"
# CARGO_TARGET_DIR: build o cho khac khi thu muc nay bi danh dau chi doc (o dong bo).
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
Copy-Item (Join-Path $target "release\QHFileManager.exe") (Join-Path $out $exeAsset) -Force

# 2. Bo cai
Write-Host "== Tao bo cai" -ForegroundColor Cyan
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) { $iscc = "$env:ProgramFiles\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $iscc)) { throw "Khong thay Inno Setup 6 (ISCC.exe)." }
# Phan mem diet virus doi khi khoa file vua tao (loi "EndUpdateResource failed"): thu lai vai lan.
for ($try = 1; $try -le 4; $try++) {
    & $iscc /Q "/DAppVersion=$Version" "/DSourceExe=$(Join-Path $out $exeAsset)" "/O$out" (Join-Path $root "installer\qhfilemanager.iss")
    if ($LASTEXITCODE -eq 0) { break }
    if ($try -eq 4) { throw "Inno Setup loi." }
    Write-Host "   Inno Setup loi, thu lai ($try)..." -ForegroundColor Yellow
    Start-Sleep -Seconds 5
}
$setupAsset = "$prefix$Version-setup.exe"
if (-not (Test-Path (Join-Path $out $setupAsset))) { throw "Khong thay $setupAsset sau khi tao bo cai." }

# Ghi chu phat hanh (app hien trong 'Co gi moi', cung duoc ky)
$notesAsset = "$prefix$Version-notes.md"
$notesText = if ($NotesFile) { Get-Content $NotesFile -Raw -Encoding UTF8 } elseif ($Notes) { $Notes } else { "QHFileManager $Version" }
[System.IO.File]::WriteAllText((Join-Path $out $notesAsset), $notesText, (New-Object System.Text.UTF8Encoding $false))

# 3. sha256 va chu ky
Write-Host "== Ky cac file" -ForegroundColor Cyan
$env:MINISIGN_SECRET_KEY = Get-Content $keyFile -Raw
try {
    foreach ($asset in @($exeAsset, $setupAsset, $notesAsset)) {
        $file = Join-Path $out $asset
        $hash = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
        [System.IO.File]::WriteAllText("$file.sha256", "$hash  $asset`n")
        $sig = cargo run -q -p xtask -- sign-file $file $asset $Version
        if ($LASTEXITCODE -ne 0) { throw "Ky $asset loi." }
        Move-Item ($sig | Select-Object -Last 1) "$file.minisig" -Force
    }
} finally {
    Remove-Item Env:\MINISIGN_SECRET_KEY -ErrorAction SilentlyContinue
}

$files = Get-ChildItem $out -File | Where-Object { $_.Name -like "$prefix$Version*" } | ForEach-Object { $_.FullName }
Write-Host "== Da san sang trong $out" -ForegroundColor Green
$files | ForEach-Object { Write-Host "   $(Split-Path -Leaf $_)" }

# 4. Dang len GitHub
if ($NoUpload) { return }
$gh = Get-Command gh -ErrorAction SilentlyContinue
if (-not $gh) {
    Write-Host ""
    Write-Host "Chua co GitHub CLI (gh). Tai len bang tay:" -ForegroundColor Yellow
    Write-Host "  1. Mo https://github.com/$repoName/releases/new"
    Write-Host "  2. Tag: v$Version   Title: QHFileManager $Version"
    Write-Host "  3. Keo TAT CA file trong $out vao o Attach binaries, roi Publish release"
    Write-Host "  (Hoac cai gh: winget install GitHub.cli, chay 'gh auth login', roi chay lai script nay.)"
    return
}
$flags = @()
if ($env:ARKE_CHANNEL -ne "stable") { $flags += "--prerelease" }
& gh release create "v$Version" @files --repo $repoName --title "QHFileManager $Version" --notes-file (Join-Path $out $notesAsset) @flags
if ($LASTEXITCODE -ne 0) { throw "gh release create loi." }
Write-Host "== Da dang v$Version. Cac may dang dung se tu cap nhat (kiem tra khoang moi gio)." -ForegroundColor Green
