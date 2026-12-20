$ErrorActionPreference = 'Stop'

Write-Host 'Building ChatGPT Account & Network Manager for Windows...'
rustup target add x86_64-pc-windows-msvc
cargo build --release --target x86_64-pc-windows-msvc

$artifactDirectory = Join-Path (Get-Location) 'artifacts'
New-Item -ItemType Directory -Force -Path $artifactDirectory | Out-Null
Copy-Item 'target\x86_64-pc-windows-msvc\release\chatgpt-account-network-manager.exe' $artifactDirectory -Force
Write-Host "Artifact: $artifactDirectory\chatgpt-account-network-manager.exe"
